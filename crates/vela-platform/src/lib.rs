//! Camada de plataforma do Vela.
//!
//! Tudo o que o navegador precisa do sistema operacional passa por aqui, para
//! que o resto do codigo (cookies, bloqueador, abas, e no futuro o motor) seja
//! identico no Pulsar OS, no Linux e no Windows:
//!
//! | Servico            | Pulsar OS                 | Linux                       | Windows                  |
//! |--------------------|---------------------------|-----------------------------|--------------------------|
//! | relogio            | `sys_time_ms` / `sys_rtc` | `std::time`                 | `std::time`              |
//! | entropia           | `sys_getrandom`           | `getrandom(2)`              | `BCryptGenRandom`        |
//! | cofre de chaves    | (syscall de chave, futuro)| arquivo 0600 no perfil      | DPAPI (`CryptProtectData`)|
//!
//! O crate e `no_std` (com `alloc`); a feature `std` liga os backends de
//! Linux/Windows e a feature `pulsar` liga o backend do Pulsar OS.
#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt;
use zeroize::Zeroizing;

#[cfg(feature = "std")]
pub mod harden;
#[cfg(feature = "pulsar")]
pub mod pulsar;
#[cfg(feature = "std")]
pub mod secmem;
#[cfg(feature = "std")]
pub mod std_backend;

/// Tamanho da chave mestra do perfil (256 bits).
pub const MASTER_KEY_LEN: usize = 32;

/// Chave mestra; zerada da memoria quando sai de escopo.
pub type MasterKey = Zeroizing<[u8; MASTER_KEY_LEN]>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlatformError {
    /// A fonte de entropia falhou (nunca usar chave fraca: o chamador aborta).
    Entropy,
    /// O cofre de chaves do sistema recusou ou nao existe.
    KeyStore(&'static str),
    /// Erro de E/S ao ler ou gravar o perfil.
    Io(&'static str),
    /// Dado protegido corrompido.
    Corrupt,
    /// O perfil foi criado em outro PC (outro TPM) ou por outro usuario
    /// (outra DPAPI): esta maquina nao tem como abrir a chave.
    ForeignProfile,
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlatformError::Entropy => write!(f, "fonte de entropia indisponivel"),
            PlatformError::KeyStore(m) => write!(f, "cofre de chaves: {m}"),
            PlatformError::Io(m) => write!(f, "E/S: {m}"),
            PlatformError::Corrupt => write!(f, "dado protegido corrompido"),
            PlatformError::ForeignProfile => write!(f, "perfil de outro PC ou de outro usuario"),
        }
    }
}

/// Relogio do sistema.
pub trait Clock: Send + Sync {
    /// Segundos desde 1970-01-01 UTC (validade de cookies e certificados).
    fn unix_time(&self) -> i64;
    /// Milissegundos monotonicos (politicas de abas, timers).
    fn monotonic_ms(&self) -> u64;
}

/// Entropia criptografica.
pub trait Entropy: Send + Sync {
    fn fill(&self, out: &mut [u8]) -> Result<(), PlatformError>;
}

/// Guarda a chave mestra do perfil protegida pelo sistema operacional.
///
/// A chave nunca vai para o disco em claro: no Windows ela e embrulhada pela
/// DPAPI (so o mesmo usuario na mesma maquina desembrulha), no Pulsar OS a
/// ideia e o kernel guardar a chave e entrega-la so ao binario do Vela.
pub trait KeyStore: Send + Sync {
    /// Le a chave do perfil; cria e grava uma nova se ainda nao existir.
    fn load_or_create(&self, entropy: &dyn Entropy) -> Result<MasterKey, PlatformError>;
}

/// Cofre so em memoria: a chave morre com o processo (modo privado e testes).
pub struct EphemeralKeyStore;

impl KeyStore for EphemeralKeyStore {
    fn load_or_create(&self, entropy: &dyn Entropy) -> Result<MasterKey, PlatformError> {
        new_key(entropy)
    }
}

/// Gera uma chave nova a partir da entropia do sistema.
pub fn new_key(entropy: &dyn Entropy) -> Result<MasterKey, PlatformError> {
    let mut k = Zeroizing::new([0u8; MASTER_KEY_LEN]);
    entropy.fill(&mut k[..])?;
    if k.iter().all(|&b| b == 0) {
        return Err(PlatformError::Entropy);
    }
    Ok(k)
}

/// Bytes aleatorios num `Vec` (conveniencia).
pub fn random_vec(entropy: &dyn Entropy, n: usize) -> Result<Vec<u8>, PlatformError> {
    let mut v = alloc::vec![0u8; n];
    entropy.fill(&mut v)?;
    Ok(v)
}

/// Uma chave guardada fora do alcance de leitores de memoria: so fica
/// legivel durante `with`.
pub trait KeyCell: Send + Sync {
    fn with(&self, f: &mut dyn FnMut(&[u8; MASTER_KEY_LEN]));
}

/// Onde guardar chaves em uso.
pub trait SecretMemory: Send + Sync {
    /// Copia `key` para memoria protegida (o chamador apaga a original).
    fn protect(&self, key: &[u8; MASTER_KEY_LEN]) -> Box<dyn KeyCell>;
}

/// Chave no heap comum, apagada ao liberar (sem `std` e nos testes).
pub struct PlainKey(Zeroizing<[u8; MASTER_KEY_LEN]>);

impl KeyCell for PlainKey {
    fn with(&self, f: &mut dyn FnMut(&[u8; MASTER_KEY_LEN])) {
        f(&self.0)
    }
}

pub struct PlainMemory;

impl SecretMemory for PlainMemory {
    fn protect(&self, key: &[u8; MASTER_KEY_LEN]) -> Box<dyn KeyCell> {
        Box::new(PlainKey(Zeroizing::new(*key)))
    }
}

/// Conjunto de servicos da plataforma.
pub struct Platform {
    pub clock: &'static dyn Clock,
    pub entropy: &'static dyn Entropy,
    pub keys: &'static dyn KeyStore,
    pub secrets: &'static dyn SecretMemory,
}

/// A plataforma em que o binario foi compilado (Linux/Windows com `std`,
/// Pulsar OS com `pulsar`). `profile` e o diretorio do perfil (ignorado no
/// Pulsar, onde o kernel guarda a chave).
#[cfg(feature = "std")]
pub fn native(profile: Option<&std::path::Path>) -> Platform {
    std_backend::platform(profile)
}

#[cfg(all(feature = "pulsar", not(feature = "std")))]
pub fn native() -> Platform {
    pulsar::platform()
}
