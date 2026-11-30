//! Cofre do Vela: cifra segredos (valores de cookies, e no futuro senhas e
//! tokens) com XChaCha20-Poly1305.
//!
//! * Uma chave por finalidade, derivada da chave mestra do perfil por
//!   HKDF-SHA256 (`Vault::derive`), para que vazar uma nao revele as outras.
//! * Nonce aleatorio de 192 bits por cifragem (sem risco de repeticao).
//! * Dados associados (AAD) amarram o texto cifrado ao seu contexto: um
//!   valor de cookie de `banco.com` copiado para a entrada de `evil.com` nao
//!   decifra.
//! * Texto claro devolvido em `Zeroizing`, apagado ao sair de escopo.
#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::vec::Vec;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use sha2::Sha256;
use vela_platform::{Entropy, KeyCell, MasterKey, PlainMemory, PlatformError, SecretMemory, MASTER_KEY_LEN};
use zeroize::Zeroizing;

pub const NONCE_LEN: usize = 24;
pub const TAG_LEN: usize = 16;
/// Bytes que a cifragem acrescenta ao texto claro.
pub const OVERHEAD: usize = NONCE_LEN + TAG_LEN;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultError {
    Entropy,
    /// Autenticacao falhou: dado alterado, chave errada ou AAD diferente.
    Tampered,
}

impl From<PlatformError> for VaultError {
    fn from(_: PlatformError) -> Self {
        VaultError::Entropy
    }
}

pub struct Vault {
    /// A chave fica em memoria protegida (paginas sem acesso fora do uso);
    /// o estado do cifrador e recriado a cada operacao e apagado ao fim.
    key: Box<dyn KeyCell>,
}

impl Vault {
    /// Cofre com uma chave crua de 256 bits (heap comum).
    pub fn from_key(key: &[u8; MASTER_KEY_LEN]) -> Self {
        Self::from_key_in(key, &PlainMemory)
    }

    /// Cofre com a chave guardada em `mem` (ex.: paginas travadas e sem acesso).
    pub fn from_key_in(key: &[u8; MASTER_KEY_LEN], mem: &dyn SecretMemory) -> Self {
        Self { key: mem.protect(key) }
    }

    /// Cofre com chave derivada da mestra para uma finalidade (`"cookies"`,
    /// `"senhas"` ...) por HKDF-SHA256 (RFC 5869).
    pub fn derive(master: &MasterKey, purpose: &str) -> Self {
        Self::derive_in(master, purpose, &PlainMemory)
    }

    /// Como `derive`, guardando a chave derivada em `mem`.
    pub fn derive_in(master: &MasterKey, purpose: &str, mem: &dyn SecretMemory) -> Self {
        let hk = Hkdf::<Sha256>::new(Some(b"vela-vault-v1"), &master[..]);
        let mut k = Zeroizing::new([0u8; MASTER_KEY_LEN]);
        hk.expand(purpose.as_bytes(), &mut k[..]).expect("32 bytes cabem no HKDF");
        Self::from_key_in(&k, mem)
    }

    fn with_aead<R>(&self, f: impl FnOnce(&XChaCha20Poly1305) -> R) -> R {
        let mut f = Some(f);
        let mut out = None;
        self.key.with(&mut |k| {
            // o cifrador apaga a copia da chave ao sair (ZeroizeOnDrop)
            let aead = XChaCha20Poly1305::new(Key::from_slice(k));
            out = Some((f.take().expect("uma vez"))(&aead));
        });
        out.expect("KeyCell::with chama o closure")
    }

    /// Cifra `plain` amarrado a `aad`. Saida: nonce || texto cifrado || etiqueta.
    pub fn seal(&self, entropy: &dyn Entropy, aad: &[u8], plain: &[u8]) -> Result<Vec<u8>, VaultError> {
        let mut nonce = [0u8; NONCE_LEN];
        entropy.fill(&mut nonce)?;
        let ct =
            self.with_aead(|a| a.encrypt(XNonce::from_slice(&nonce), Payload { msg: plain, aad })).map_err(|_| VaultError::Tampered)?;
        let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    /// Decifra e verifica. Qualquer bit alterado (ou AAD diferente) falha.
    pub fn open(&self, aad: &[u8], sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        if sealed.len() < OVERHEAD {
            return Err(VaultError::Tampered);
        }
        let (nonce, ct) = sealed.split_at(NONCE_LEN);
        self.with_aead(|a| a.decrypt(XNonce::from_slice(nonce), Payload { msg: ct, aad }))
            .map(Zeroizing::new)
            .map_err(|_| VaultError::Tampered)
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    struct Counter(core::sync::atomic::AtomicU8);
    impl Entropy for Counter {
        fn fill(&self, out: &mut [u8]) -> Result<(), PlatformError> {
            for b in out {
                *b = self.0.fetch_add(1, core::sync::atomic::Ordering::Relaxed) | 1;
            }
            Ok(())
        }
    }

    fn master() -> MasterKey {
        Zeroizing::new([7u8; 32])
    }

    #[test]
    fn roundtrip() {
        let e = Counter(Default::default());
        let v = Vault::derive(&master(), "cookies");
        let s = v.seal(&e, b"site", b"segredo").unwrap();
        assert_eq!(s.len(), 7 + OVERHEAD);
        assert_eq!(&v.open(b"site", &s).unwrap()[..], b"segredo");
    }

    #[test]
    fn aad_and_tamper_detected() {
        let e = Counter(Default::default());
        let v = Vault::derive(&master(), "cookies");
        let mut s = v.seal(&e, b"banco.com", b"sid=123").unwrap();
        assert_eq!(v.open(b"evil.com", &s), Err(VaultError::Tampered));
        let last = s.len() - 1;
        s[last] ^= 1;
        assert_eq!(v.open(b"banco.com", &s), Err(VaultError::Tampered));
    }

    #[test]
    fn purposes_are_isolated() {
        let e = Counter(Default::default());
        let a = Vault::derive(&master(), "cookies");
        let b = Vault::derive(&master(), "senhas");
        let s = a.seal(&e, b"", b"x").unwrap();
        assert!(b.open(b"", &s).is_err());
    }
}
