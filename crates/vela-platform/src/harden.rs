//! Endurecimento do processo do navegador contra outros programas do
//! **mesmo usuario** (o caso de um backdoor/infostealer comum, sem admin).
//!
//! Windows:
//! * DACL do processo e das threads (as que existem; chame
//!   `protect_new_threads` depois de criar mais) troca o padrao (dono = acesso total) por
//!   so `SYNCHRONIZE | QUERY_LIMITED_INFORMATION | TERMINATE`. Um programa do
//!   mesmo usuario nao consegue mais `OpenProcess(PROCESS_VM_READ)`, injetar
//!   thread (`CreateRemoteThread`), duplicar handles nem sequestrar threads
//!   (`SetThreadContext`/APC). A ACE `OWNER RIGHTS` tira do dono o direito
//!   implicito de reescrever a DACL.
//! * Politicas de mitigacao: so DLLs assinadas pela Microsoft carregam;
//!   pontos de extensao (AppInit_DLLs, hooks globais, LSPs) desligados; sem
//!   DLLs de rede ou de rotulo baixo; sem codigo dinamico.
//!
//! Linux:
//! * `PR_SET_DUMPABLE = 0`: o kernel nega `ptrace` e `/proc/<pid>/mem` a
//!   processos do mesmo usuario sem `CAP_SYS_PTRACE`.
//! * `RLIMIT_CORE = 0`: nada de core dump com cookies dentro.
//!
//! Limite: administrador/root (ou `SeDebugPrivilege`) passa por cima de tudo
//! isso. Contra eles, so o cofre do kernel (Pulsar) ou o TPM ajudam.

#[derive(Debug, Clone)]
pub struct Measure {
    pub name: &'static str,
    pub applied: bool,
}

/// Aplica todas as protecoes disponiveis; chame no inicio do `main`.
/// Devolve o que foi aplicado.
pub fn harden_process() -> Vec<Measure> {
    os::harden()
}

/// Protege as threads criadas depois de `harden_process` (chame depois de
/// subir pools de threads). No Linux nao e preciso (vale o processo todo).
pub fn protect_new_threads() -> bool {
    #[cfg(windows)]
    // SAFETY: so chamadas Win32 sobre o proprio processo.
    return unsafe { os::protect_threads() };
    #[cfg(not(windows))]
    true
}

#[cfg(windows)]
mod os {
    use super::Measure;
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SetSecurityInfo, SDDL_REVISION_1, SE_KERNEL_OBJECT,
    };
    use windows_sys::Win32::Security::{
        GetSecurityDescriptorDacl, ACL, DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    };
    use windows_sys::Win32::Storage::FileSystem::WRITE_DAC;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, OpenThread, ProcessDynamicCodePolicy, ProcessExtensionPointDisablePolicy,
        ProcessImageLoadPolicy, ProcessSignaturePolicy, SetProcessMitigationPolicy, PROCESS_MITIGATION_POLICY,
    };

    /// SYSTEM: tudo. Dono e qualquer outro: SYNCHRONIZE (0x100000) |
    /// READ_CONTROL (0x20000) | PROCESS_QUERY_LIMITED_INFORMATION (0x1000) |
    /// PROCESS_QUERY_INFORMATION (0x400) | TERMINATE (0x1): o Gerenciador de
    /// Tarefas e o `taskkill` continuam encerrando o Vela, mas nada le, escreve
    /// ou injeta na memoria (VM_READ 0x10, VM_WRITE 0x20, VM_OPERATION 0x8,
    /// CREATE_THREAD 0x2 e DUP_HANDLE 0x40 ficam de fora).
    /// Para threads, 0x0800 e THREAD_QUERY_LIMITED_INFORMATION.
    const PROCESS_SDDL: &str = "D:P(A;;GA;;;SY)(A;;0x121401;;;OW)(A;;0x121401;;;WD)";
    const THREAD_SDDL: &str = "D:P(A;;GA;;;SY)(A;;0x100800;;;OW)(A;;0x100800;;;WD)";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// Descritor a partir de SDDL; devolve (descritor para LocalFree, DACL).
    unsafe fn dacl(sddl: &str) -> Option<(PSECURITY_DESCRIPTOR, *mut ACL)> {
        let w = wide(sddl);
        let mut sd: PSECURITY_DESCRIPTOR = core::ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(w.as_ptr(), SDDL_REVISION_1, &mut sd, core::ptr::null_mut()) == 0 {
            return None;
        }
        let (mut present, mut defaulted) = (0, 0);
        let mut acl: *mut ACL = core::ptr::null_mut();
        if GetSecurityDescriptorDacl(sd, &mut present, &mut acl, &mut defaulted) == 0 || present == 0 {
            LocalFree(sd as _);
            return None;
        }
        Some((sd, acl))
    }

    unsafe fn set_object_dacl(h: HANDLE, sddl: &str) -> bool {
        let Some((sd, acl)) = dacl(sddl) else { return false };
        let r = SetSecurityInfo(
            h,
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            core::ptr::null_mut(),
            core::ptr::null_mut(),
            acl,
            core::ptr::null(),
        );
        LocalFree(sd as _);
        r == 0
    }

    /// Aplica a DACL restrita a todas as threads atuais do processo. (A DACL
    /// padrao do token nao serve: ela vale para qualquer objeto novo, e os
    /// pipes e eventos do proprio processo ficariam inacessiveis.)
    pub(super) unsafe fn protect_threads() -> bool {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snap == INVALID_HANDLE_VALUE {
            return false;
        }
        let pid = GetCurrentProcessId();
        let mut te: THREADENTRY32 = core::mem::zeroed();
        te.dwSize = core::mem::size_of::<THREADENTRY32>() as u32;
        let mut all = true;
        let mut more = Thread32First(snap, &mut te) != 0;
        while more {
            if te.th32OwnerProcessID == pid {
                let h = OpenThread(WRITE_DAC, 0, te.th32ThreadID);
                all &= !h.is_null() && set_object_dacl(h, THREAD_SDDL);
                if !h.is_null() {
                    CloseHandle(h);
                }
            }
            more = Thread32Next(snap, &mut te) != 0;
        }
        CloseHandle(snap);
        all
    }

    unsafe fn mitigate(policy: PROCESS_MITIGATION_POLICY, flags: u32) -> bool {
        SetProcessMitigationPolicy(policy, &flags as *const u32 as _, 4) != 0
    }

    pub fn harden() -> Vec<Measure> {
        // SAFETY: chamadas Win32 sobre o proprio processo, com buffers validos.
        unsafe {
            vec![
                Measure {
                    name: "DACL do processo (sem leitura/escrita de memoria por outros)",
                    applied: set_object_dacl(GetCurrentProcess(), PROCESS_SDDL),
                },
                Measure { name: "DACL das threads (sem injecao/sequestro)", applied: protect_threads() },
                Measure { name: "so DLLs assinadas pela Microsoft", applied: mitigate(ProcessSignaturePolicy, 1) },
                Measure {
                    name: "pontos de extensao desligados (AppInit, hooks)",
                    applied: mitigate(ProcessExtensionPointDisablePolicy, 1),
                },
                Measure { name: "sem DLLs remotas / de rotulo baixo; System32 primeiro", applied: mitigate(ProcessImageLoadPolicy, 0b111) },
                Measure { name: "sem codigo dinamico (ACG)", applied: mitigate(ProcessDynamicCodePolicy, 1) },
            ]
        }
    }
}

#[cfg(unix)]
mod os {
    use super::Measure;

    pub fn harden() -> Vec<Measure> {
        let mut v = Vec::new();
        #[cfg(target_os = "linux")]
        // SAFETY: prctl com argumentos inteiros.
        v.push(Measure {
            name: "PR_SET_DUMPABLE=0 (sem ptrace nem /proc/pid/mem)",
            applied: unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } == 0,
        });
        let lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: estrutura valida.
        v.push(Measure { name: "sem core dumps", applied: unsafe { libc::setrlimit(libc::RLIMIT_CORE, &lim) } == 0 });
        v
    }
}

#[cfg(not(any(windows, unix)))]
mod os {
    pub fn harden() -> Vec<super::Measure> {
        Vec::new()
    }
}
