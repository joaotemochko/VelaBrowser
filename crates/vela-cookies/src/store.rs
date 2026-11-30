//! Persistencia do pote: so cookies com validade (os de sessao morrem com o
//! navegador). O arquivo e cifrado inteiro com o cofre de cookies, e cada
//! valor continua cifrado por dentro: mesmo com o arquivo e a chave do
//! arquivo, um valor nao muda de dominio sem quebrar a autenticacao.
//!
//! Formato (antes de cifrar): `VCJ1` · n:u32 · n registros com campos
//! prefixados por tamanho (little endian).

use crate::{CookieJar, SameSite, Stored};
use alloc::string::String;
use alloc::vec::Vec;

const MAGIC_V1: &[u8; 4] = b"VCJ1";
/// v2: + lista de sites "manter conectado"
const MAGIC: &[u8; 4] = b"VCJ2";
const FILE_AAD: &[u8] = b"vela-cookie-store/v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreError {
    /// Arquivo alterado, de outro perfil ou de outra maquina.
    Tampered,
    Format,
    Crypto,
}

struct W(Vec<u8>);
impl W {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i64(&mut self, v: i64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn bytes(&mut self, b: &[u8]) {
        self.u32(b.len() as u32);
        self.0.extend_from_slice(b);
    }
}

struct R<'a>(&'a [u8]);
impl<'a> R<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], StoreError> {
        if self.0.len() < n {
            return Err(StoreError::Format);
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn u8(&mut self) -> Result<u8, StoreError> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Result<u32, StoreError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i64(&mut self) -> Result<i64, StoreError> {
        Ok(i64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn bytes(&mut self) -> Result<&'a [u8], StoreError> {
        let n = self.u32()? as usize;
        self.take(n)
    }
    fn string(&mut self) -> Result<String, StoreError> {
        core::str::from_utf8(self.bytes()?).map(String::from).map_err(|_| StoreError::Format)
    }
}

fn ss_to_u8(s: SameSite) -> u8 {
    match s {
        SameSite::Strict => 0,
        SameSite::Lax => 1,
        SameSite::None => 2,
    }
}
fn ss_from_u8(v: u8) -> Result<SameSite, StoreError> {
    Ok(match v {
        0 => SameSite::Strict,
        1 => SameSite::Lax,
        2 => SameSite::None,
        _ => return Err(StoreError::Format),
    })
}

impl CookieJar {
    /// Serializa e cifra os cookies persistentes (validos em `now`).
    pub fn export(&self, now: i64) -> Result<Vec<u8>, StoreError> {
        let keep: Vec<&Stored> = self.cookies.iter().filter(|c| self.persistable(c, now)).collect();
        let mut w = W(Vec::new());
        w.0.extend_from_slice(MAGIC);
        w.u32(self.remembered.len() as u32);
        for s in &self.remembered {
            w.bytes(s.as_bytes());
        }
        w.u32(keep.len() as u32);
        for c in keep {
            w.bytes(c.name.as_bytes());
            w.bytes(&c.sealed);
            w.bytes(c.domain.as_bytes());
            w.u8(c.host_only as u8);
            w.bytes(c.path.as_bytes());
            w.i64(c.expires.unwrap_or(0));
            w.u8((c.secure as u8) | (c.http_only as u8) << 1 | (c.partition.is_some() as u8) << 2);
            w.u8(ss_to_u8(c.same_site));
            w.bytes(c.partition.as_deref().unwrap_or("").as_bytes());
            w.i64(c.created);
            w.i64(c.last_access);
        }
        let plain = zeroize::Zeroizing::new(w.0);
        self.vault.seal(self.entropy, FILE_AAD, &plain).map_err(|_| StoreError::Crypto)
    }

    /// Carrega um arquivo de `export`, substituindo o conteudo atual.
    pub fn import(&mut self, blob: &[u8], now: i64) -> Result<usize, StoreError> {
        let plain = self.vault.open(FILE_AAD, blob).map_err(|_| StoreError::Tampered)?;
        let mut r = R(&plain);
        let magic = r.take(4)?;
        let mut remembered = Vec::new();
        if magic == MAGIC {
            for _ in 0..r.u32()? {
                remembered.push(r.string()?);
            }
        } else if magic != MAGIC_V1 {
            return Err(StoreError::Format);
        }
        let n = r.u32()? as usize;
        let mut out = Vec::with_capacity(n.min(self.policy.max_total));
        for _ in 0..n {
            let name = r.string()?;
            let sealed = r.bytes()?.to_vec();
            let domain = r.string()?;
            let host_only = r.u8()? != 0;
            let path = r.string()?;
            let expires = r.i64()?;
            let flags = r.u8()?;
            let same_site = ss_from_u8(r.u8()?)?;
            let part = r.string()?;
            let created = r.i64()?;
            let last_access = r.i64()?;
            let c = Stored {
                name,
                sealed,
                domain,
                host_only,
                path,
                expires: Some(expires),
                secure: flags & 1 != 0,
                http_only: flags & 2 != 0,
                same_site,
                partition: if flags & 4 != 0 { Some(part) } else { None },
                created,
                seq: 0,
                last_access,
            };
            if !c.expired(now) {
                out.push(c);
            }
        }
        for (i, c) in out.iter_mut().enumerate() {
            c.seq = i as u64;
        }
        self.seq = out.len() as u64;
        let count = out.len();
        self.cookies = out;
        self.remembered = remembered;
        Ok(count)
    }
}
