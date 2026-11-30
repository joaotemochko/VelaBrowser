//! Memoria protegida para chaves em uso.
//!
//! Layout: `[guarda][chave][guarda]`, uma pagina cada. As guardas nunca tem
//! acesso; a pagina da chave fica **travada na RAM** (nao vai para o swap
//! nem para o arquivo de hibernacao), fora de core dumps e **sem nenhuma
//! permissao** (`PAGE_NOACCESS` / `PROT_NONE`) exceto durante `with`.
//!
//! Efeito contra um backdoor: um scanner que varre a memoria do processo
//! (`ReadProcessMemory`, `/proc/<pid>/mem`) recebe erro nessas paginas, e
//! um estouro de buffer no proprio Vela que tente ler a chave cai numa
//! pagina-guarda e derruba o processo em vez de vazar o segredo.

use crate::{KeyCell, SecretMemory, MASTER_KEY_LEN};
use std::sync::Mutex;

pub struct LockedMemory;

impl SecretMemory for LockedMemory {
    fn protect(&self, key: &[u8; MASTER_KEY_LEN]) -> Box<dyn KeyCell> {
        match LockedKey::new(key) {
            Some(k) => Box::new(k),
            // sem paginas protegidas (limite de mlock, por exemplo): heap comum
            None => crate::PlainMemory.protect(key),
        }
    }
}

pub struct LockedKey {
    base: *mut u8,
    page: usize,
    /// serializa `with`: duas threads nao podem abrir/fechar a pagina juntas
    gate: Mutex<()>,
}

// SAFETY: a pagina so e acessada sob `gate`.
unsafe impl Send for LockedKey {}
unsafe impl Sync for LockedKey {}

impl LockedKey {
    pub fn new(key: &[u8; MASTER_KEY_LEN]) -> Option<Self> {
        let page = os::page_size();
        // SAFETY: regiao nova, de uso exclusivo desta estrutura.
        unsafe {
            let base = os::alloc(3 * page)?;
            let data = base.add(page);
            os::lock(data, page);
            core::ptr::copy_nonoverlapping(key.as_ptr(), data, MASTER_KEY_LEN);
            os::protect(base, page, os::Prot::None);
            os::protect(base.add(2 * page), page, os::Prot::None);
            os::protect(data, page, os::Prot::None);
            Some(Self { base, page, gate: Mutex::new(()) })
        }
    }

    /// Endereco da chave (para o teste de backdoor do `vela-tool`).
    pub fn address(&self) -> usize {
        self.base as usize + self.page
    }
}

impl KeyCell for LockedKey {
    fn with(&self, f: &mut dyn FnMut(&[u8; MASTER_KEY_LEN])) {
        let _g = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: pagina da chave, aberta so para leitura e fechada logo depois.
        unsafe {
            let data = self.base.add(self.page);
            os::protect(data, self.page, os::Prot::Read);
            f(&*(data as *const [u8; MASTER_KEY_LEN]));
            os::protect(data, self.page, os::Prot::None);
        }
    }
}

impl Drop for LockedKey {
    fn drop(&mut self) {
        // SAFETY: regiao alocada em `new`.
        unsafe {
            let data = self.base.add(self.page);
            os::protect(data, self.page, os::Prot::ReadWrite);
            for i in 0..self.page {
                core::ptr::write_volatile(data.add(i), 0);
            }
            os::unlock(data, self.page);
            os::free(self.base, 3 * self.page);
        }
    }
}

#[cfg(windows)]
mod os {
    use windows_sys::Win32::System::Memory::*;
    use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};

    pub enum Prot {
        None,
        Read,
        ReadWrite,
    }

    pub fn page_size() -> usize {
        // SAFETY: preenche a estrutura.
        unsafe {
            let mut si: SYSTEM_INFO = core::mem::zeroed();
            GetSystemInfo(&mut si);
            si.dwPageSize as usize
        }
    }
    pub unsafe fn alloc(n: usize) -> Option<*mut u8> {
        let p = VirtualAlloc(core::ptr::null(), n, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) as *mut u8;
        (!p.is_null()).then_some(p)
    }
    pub unsafe fn lock(p: *mut u8, n: usize) {
        VirtualLock(p as _, n);
    }
    pub unsafe fn unlock(p: *mut u8, n: usize) {
        VirtualUnlock(p as _, n);
    }
    pub unsafe fn protect(p: *mut u8, n: usize, prot: Prot) {
        let v = match prot {
            Prot::None => PAGE_NOACCESS,
            Prot::Read => PAGE_READONLY,
            Prot::ReadWrite => PAGE_READWRITE,
        };
        let mut old = 0;
        VirtualProtect(p as _, n, v, &mut old);
    }
    pub unsafe fn free(p: *mut u8, _n: usize) {
        VirtualFree(p as _, 0, MEM_RELEASE);
    }
}

#[cfg(unix)]
mod os {
    pub enum Prot {
        None,
        Read,
        ReadWrite,
    }

    pub fn page_size() -> usize {
        // SAFETY: consulta simples.
        unsafe { libc::sysconf(libc::_SC_PAGESIZE) as usize }
    }
    pub unsafe fn alloc(n: usize) -> Option<*mut u8> {
        let p = libc::mmap(core::ptr::null_mut(), n, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1, 0);
        if p == libc::MAP_FAILED {
            return None;
        }
        #[cfg(target_os = "linux")]
        libc::madvise(p, n, libc::MADV_DONTDUMP);
        Some(p as *mut u8)
    }
    pub unsafe fn lock(p: *mut u8, n: usize) {
        libc::mlock(p as _, n);
    }
    pub unsafe fn unlock(p: *mut u8, n: usize) {
        libc::munlock(p as _, n);
    }
    pub unsafe fn protect(p: *mut u8, n: usize, prot: Prot) {
        let v = match prot {
            Prot::None => libc::PROT_NONE,
            Prot::Read => libc::PROT_READ,
            Prot::ReadWrite => libc::PROT_READ | libc::PROT_WRITE,
        };
        libc::mprotect(p as _, n, v);
    }
    pub unsafe fn free(p: *mut u8, n: usize) {
        libc::munmap(p as _, n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_readable_only_inside_with() {
        let k = LockedKey::new(&[9u8; 32]).expect("paginas protegidas");
        let mut seen = [0u8; 32];
        k.with(&mut |key| seen = *key);
        assert_eq!(seen, [9u8; 32]);
        // fora do `with`, a pagina nao tem acesso: confirmamos pelo SO
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Memory::{VirtualQuery, MEMORY_BASIC_INFORMATION, PAGE_NOACCESS};
            let mut mbi: MEMORY_BASIC_INFORMATION = core::mem::zeroed();
            VirtualQuery(k.address() as _, &mut mbi, core::mem::size_of::<MEMORY_BASIC_INFORMATION>());
            assert_eq!(mbi.Protect, PAGE_NOACCESS);
        }
    }

    #[test]
    fn concurrent_use() {
        let k = std::sync::Arc::new(LockedKey::new(&[3u8; 32]).unwrap());
        let hs: Vec<_> = (0..8)
            .map(|_| {
                let k = k.clone();
                std::thread::spawn(move || {
                    for _ in 0..2000 {
                        k.with(&mut |key| assert_eq!(key[31], 3));
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
    }
}
