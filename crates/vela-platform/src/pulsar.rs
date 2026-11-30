//! Backend do Pulsar OS: chama as syscalls expostas pelo `pulsar.h`.
//!
//! As assinaturas abaixo seguem o uso no motor C (`tls.c`, `js.c`):
//! `u64 sys_time_ms(void)`, `u64 sys_rtc(void)` (segundos Unix) e
//! `sys_getrandom(void* buf, u64 n)` (nao zero = sucesso; com `n == 0`
//! informa se ha fonte de entropia). Confira com o `pulsar.h` do kernel.
//!
//! Cofre de chaves: o kernel ainda nao tem um servico de chaves, entao a chave
//! mestra e efemera (cookies persistentes nao sobrevivem a reinicializacao).
//! Proposta de syscall em `docs/PULSAR.md`.

use crate::{Clock, Entropy, EphemeralKeyStore, PlainMemory, Platform, PlatformError};

extern "C" {
    fn sys_time_ms() -> u64;
    fn sys_rtc() -> u64;
    fn sys_getrandom(buf: *mut u8, n: u64) -> i64;
}

pub struct PulsarClock;

impl Clock for PulsarClock {
    fn unix_time(&self) -> i64 {
        // SAFETY: syscall sem argumentos.
        unsafe { sys_rtc() as i64 }
    }
    fn monotonic_ms(&self) -> u64 {
        // SAFETY: syscall sem argumentos.
        unsafe { sys_time_ms() }
    }
}

pub struct PulsarEntropy;

impl Entropy for PulsarEntropy {
    fn fill(&self, out: &mut [u8]) -> Result<(), PlatformError> {
        if out.is_empty() {
            return Ok(());
        }
        // SAFETY: `out` e um buffer valido de `out.len()` bytes.
        let ok = unsafe { sys_getrandom(core::ptr::null_mut(), 0) != 0 && sys_getrandom(out.as_mut_ptr(), out.len() as u64) != 0 };
        if ok {
            Ok(())
        } else {
            Err(PlatformError::Entropy)
        }
    }
}

pub fn platform() -> Platform {
    static CLOCK: PulsarClock = PulsarClock;
    static ENTROPY: PulsarEntropy = PulsarEntropy;
    static KEYS: EphemeralKeyStore = EphemeralKeyStore;
    // TODO(kernel): paginas sem acesso para outros processos (ver docs/PULSAR.md)
    static SECRETS: PlainMemory = PlainMemory;
    Platform { clock: &CLOCK, entropy: &ENTROPY, keys: &KEYS, secrets: &SECRETS }
}
