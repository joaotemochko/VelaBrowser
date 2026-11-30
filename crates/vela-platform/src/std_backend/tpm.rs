//! TPM no Windows: chave RSA-2048 persistente e **nao exportavel** no
//! Microsoft Platform Crypto Provider. A chave mestra do Vela e cifrada com
//! ela; decifrar exige o chip TPM desta maquina.

use crate::PlatformError;
use windows_sys::Win32::Security::Cryptography::{
    NCryptCreatePersistedKey, NCryptDecrypt, NCryptDeleteKey, NCryptEncrypt, NCryptFinalizeKey, NCryptFreeObject, NCryptOpenKey,
    NCryptOpenStorageProvider, NCryptSetProperty, NCRYPT_KEY_HANDLE, NCRYPT_PROV_HANDLE,
};
use zeroize::Zeroizing;

const PROVIDER: &str = "Microsoft Platform Crypto Provider";
const NCRYPT_PAD_PKCS1_FLAG: u32 = 0x2;
const NCRYPT_SILENT_FLAG: u32 = 0x40;
const NTE_BAD_KEYSET: i32 = 0x8009_0016_u32 as i32;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

struct Prov(NCRYPT_PROV_HANDLE);
impl Drop for Prov {
    fn drop(&mut self) {
        // SAFETY: handle aberto por NCryptOpenStorageProvider.
        unsafe { NCryptFreeObject(self.0) };
    }
}
struct Key(NCRYPT_KEY_HANDLE);
impl Drop for Key {
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: handle de chave valido.
            unsafe { NCryptFreeObject(self.0) };
        }
    }
}

fn provider() -> Option<Prov> {
    let name = wide(PROVIDER);
    let mut h: NCRYPT_PROV_HANDLE = 0;
    // SAFETY: ponteiros validos.
    let r = unsafe { NCryptOpenStorageProvider(&mut h, name.as_ptr(), 0) };
    (r == 0).then_some(Prov(h))
}

/// Abre a chave do Vela no TPM; cria se `create` e ela nao existir.
fn key(p: &Prov, name: &str, create: bool) -> Option<Key> {
    let n = wide(name);
    let mut k: NCRYPT_KEY_HANDLE = 0;
    // SAFETY: ponteiros validos; handles liberados pelos Drop.
    unsafe {
        let r = NCryptOpenKey(p.0, &mut k, n.as_ptr(), 0, NCRYPT_SILENT_FLAG);
        if r == 0 {
            return Some(Key(k));
        }
        if r != NTE_BAD_KEYSET || !create {
            return None;
        }
        let alg = wide("RSA");
        if NCryptCreatePersistedKey(p.0, &mut k, alg.as_ptr(), n.as_ptr(), 0, 0) != 0 {
            return None;
        }
        let key = Key(k);
        let len: u32 = 2048;
        let prop = wide("Length");
        NCryptSetProperty(key.0, prop.as_ptr(), &len as *const u32 as *const u8, 4, 0);
        if NCryptFinalizeKey(key.0, NCRYPT_SILENT_FLAG) != 0 {
            NCryptDeleteKey(key.0, 0);
            let mut key = key;
            key.0 = 0; // NCryptDeleteKey ja liberou o handle
            return None;
        }
        Some(key)
    }
}

pub fn available() -> bool {
    provider().is_some()
}

/// Cifra `data` (ate 245 bytes) com a chave do TPM; `None` se nao ha TPM.
pub fn wrap(name: &str, data: &[u8]) -> Option<Vec<u8>> {
    let p = provider()?;
    let k = key(&p, name, true)?;
    let mut out = vec![0u8; 512];
    let mut n = 0u32;
    // SAFETY: buffers com os tamanhos informados.
    let r = unsafe {
        NCryptEncrypt(
            k.0,
            data.as_ptr(),
            data.len() as u32,
            core::ptr::null(),
            out.as_mut_ptr(),
            out.len() as u32,
            &mut n,
            NCRYPT_PAD_PKCS1_FLAG,
        )
    };
    if r != 0 {
        return None;
    }
    out.truncate(n as usize);
    // so confia no TPM se a volta funciona (chip ocupado/bloqueado: usa so DPAPI)
    let back = unwrap(name, &out).ok()?;
    (back.as_slice() == data).then_some(out)
}

/// Erros do TPM que passam sozinhos (chip ocupado, reiniciando): nesses
/// casos o perfil NAO e de outra maquina e nada no disco pode ser mexido.
fn transient(r: i32) -> bool {
    let u = r as u32;
    u == 0x8009_0030 // NTE_DEVICE_NOT_READY
        || u == 0x8028_0800 // TPM_E_RETRY
        || u == 0x8028_0801 // TPM_E_NEEDS_SELFTEST
        || u == 0x8028_0802 // TPM_E_DOING_SELFTEST
        || u == 0x8029_0400 // TBS_E_INTERNAL_ERROR / servico ocupado
        || u == 0x8028_0922 // TPM_20_E_RETRY
        || u == 0x8028_0908 // TPM_20_E_YIELDED
}

/// Decifra com a chave do Vela **neste** TPM.
/// * sem TPM, sem a chave, ou a chave nao abre o dado -> `ForeignProfile`
///   (o perfil foi selado no TPM de outra maquina);
/// * chip ocupado -> `KeyStore` (tente de novo depois; nao mexer no perfil).
pub fn unwrap(name: &str, data: &[u8]) -> Result<Zeroizing<Vec<u8>>, PlatformError> {
    let p = provider().ok_or(PlatformError::ForeignProfile)?;
    let k = key(&p, name, false).ok_or(PlatformError::ForeignProfile)?;
    let mut out = Zeroizing::new(vec![0u8; 512]);
    let mut n = 0u32;
    // SAFETY: buffers com os tamanhos informados.
    let r = unsafe {
        NCryptDecrypt(
            k.0,
            data.as_ptr(),
            data.len() as u32,
            core::ptr::null(),
            out.as_mut_ptr(),
            out.len() as u32,
            &mut n,
            NCRYPT_PAD_PKCS1_FLAG | NCRYPT_SILENT_FLAG,
        )
    };
    if r != 0 {
        return Err(if transient(r) { PlatformError::KeyStore("TPM ocupado") } else { PlatformError::ForeignProfile });
    }
    out.truncate(n as usize);
    Ok(out)
}

/// Apaga a chave do TPM (testes; "esquecer este perfil").
pub fn delete(name: &str) {
    if let Some(p) = provider() {
        if let Some(mut k) = key(&p, name, false) {
            // SAFETY: handle valido; NCryptDeleteKey o libera.
            unsafe { NCryptDeleteKey(k.0, 0) };
            k.0 = 0;
        }
    }
}
