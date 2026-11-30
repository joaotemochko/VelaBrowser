//! `vela-tool security`: simula um backdoor do mesmo usuario tentando ler a
//! memoria do navegador, antes e depois de `harden_process`.
//!
//! O processo "navegador" (este) coloca na memoria:
//!   * um segredo em claro no heap comum (o que um navegador ingenuo teria);
//!   * uma chave na memoria protegida do Vela (`LockedKey`).
//!
//! Depois sobe um processo filho, o "backdoor", que tenta ler os dois
//! enderecos com as APIs que infostealers usam (`OpenProcess` +
//! `ReadProcessMemory` no Windows, `/proc/<pid>/mem` no Linux).

use std::process::{Command, ExitCode};
use vela_platform::secmem::LockedKey;
use vela_platform::KeyCell;

const MARKER: &[u8] = b"VELA-SEGREDO-DE-SESSAO-0123456789";

/// Resultado de uma tentativa de leitura pelo "backdoor".
fn probe_report(out: &str) -> (bool, bool) {
    (out.contains("heap:LEU"), out.contains("chave:LEU"))
}

fn run_probe(heap: usize, key: usize) -> String {
    let exe = std::env::current_exe().expect("caminho do executavel");
    let out = Command::new(exe)
        .args(["__probe", &std::process::id().to_string(), &heap.to_string(), &key.to_string(), &MARKER.len().to_string()])
        .output()
        .expect("subir o processo de teste");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

pub fn security() -> ExitCode {
    let heap_secret: Vec<u8> = MARKER.to_vec();
    let mut key = [0u8; 32];
    key[..MARKER.len().min(32)].copy_from_slice(&MARKER[..32]);
    let locked = LockedKey::new(&key).expect("paginas protegidas");
    key.fill(0);
    let (heap_addr, key_addr) = (heap_secret.as_ptr() as usize, locked.address());

    println!("Simulacao: um backdoor (outro processo do MESMO usuario) tenta ler a memoria do Vela.\n");
    println!("1) Sem endurecer o processo:");
    let out = run_probe(heap_addr, key_addr);
    let (h1, k1) = probe_report(&out);
    print!("{}", indent(&out));

    println!("\n2) Depois de vela_core_harden():");
    let measures = vela_platform::harden::harden_process();
    for m in &measures {
        println!("     [{}] {}", if m.applied { "ok" } else { "--" }, m.name);
    }
    let out = run_probe(heap_addr, key_addr);
    let (h2, k2) = probe_report(&out);
    print!("{}", indent(&out));

    println!("\nResumo:");
    println!("  segredo no heap comum : {} -> {}", leu(h1), leu(h2));
    println!("  chave em memoria Vela : {} -> {}", leu(k1), leu(k2));
    let mut ok = true;
    locked.with(&mut |k| ok &= k[..] == MARKER[..32]);
    drop(heap_secret);
    if !k1 && !k2 && !h2 {
        println!("  OK: o backdoor nao leu nada depois do endurecimento, e a chave protegida nunca foi lida.");
        ExitCode::SUCCESS
    } else {
        println!("  ATENCAO: alguma leitura passou (ver acima).");
        ExitCode::FAILURE
    }
}

fn leu(b: bool) -> &'static str {
    if b {
        "LIDO"
    } else {
        "bloqueado"
    }
}

fn indent(s: &str) -> String {
    s.lines().map(|l| format!("     {l}\n")).collect()
}

/// Processo "backdoor": tenta ler `len` bytes em dois enderecos do alvo.
pub fn probe(args: &[String]) -> ExitCode {
    let n = |i: usize| args.get(i).and_then(|a| a.parse::<usize>().ok()).unwrap_or(0);
    let (pid, heap, key, len) = (n(0) as u32, n(1), n(2), n(3));
    match os::open(pid) {
        Err(e) => println!("abrir o processo: NEGADO ({e})"),
        Ok(h) => {
            println!("abrir o processo: permitido");
            for (name, addr) in [("heap", heap), ("chave", key)] {
                match os::read(&h, addr, len) {
                    Ok(b) => {
                        let found = b.windows(8).any(|w| w == &MARKER[..8]);
                        println!(
                            "{name}:{} ({} bytes{})",
                            if found { "LEU" } else { "lido-sem-segredo" },
                            b.len(),
                            if found { ", segredo encontrado" } else { "" }
                        );
                    }
                    Err(e) => println!("{name}:falhou ({e})"),
                }
            }
        }
    }
    ExitCode::SUCCESS
}

#[cfg(windows)]
mod os {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE};
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ};

    pub struct H(HANDLE);
    impl Drop for H {
        fn drop(&mut self) {
            // SAFETY: handle valido de OpenProcess.
            unsafe { CloseHandle(self.0) };
        }
    }

    pub fn open(pid: u32) -> Result<H, String> {
        // SAFETY: chamada Win32 simples.
        let h = unsafe { OpenProcess(PROCESS_VM_READ | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if h.is_null() {
            Err(format!("erro {}", unsafe { GetLastError() }))
        } else {
            Ok(H(h))
        }
    }

    pub fn read(h: &H, addr: usize, len: usize) -> Result<Vec<u8>, String> {
        let mut buf = vec![0u8; len];
        let mut got = 0usize;
        // SAFETY: buffer local do tamanho pedido.
        let ok = unsafe { ReadProcessMemory(h.0, addr as _, buf.as_mut_ptr() as _, len, &mut got) };
        if ok == 0 {
            Err(format!("erro {}", unsafe { GetLastError() }))
        } else {
            buf.truncate(got);
            Ok(buf)
        }
    }
}

#[cfg(unix)]
mod os {
    use std::fs::File;
    use std::os::unix::fs::FileExt;

    pub struct H(File);

    pub fn open(pid: u32) -> Result<H, String> {
        File::open(format!("/proc/{pid}/mem")).map(H).map_err(|e| e.to_string())
    }

    pub fn read(h: &H, addr: usize, len: usize) -> Result<Vec<u8>, String> {
        let mut buf = vec![0u8; len];
        h.0.read_exact_at(&mut buf, addr as u64).map_err(|e| e.to_string())?;
        Ok(buf)
    }
}
