//! Nucleo de seguranca do navegador: perfil preso a este PC/usuario (TPM no
//! Windows, chave do SO no Linux), pote de cookies cifrado, Shield e os
//! arquivos cifrados do perfil (historico, sessao das abas).
//!
//! Mesmo comportamento de `vela_core_init` (crates/vela-ffi), mas sem a
//! camada C: o cliente HTTP do `vela-net` e dono do pote de cookies.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use vela_cookies::{Access, CookieJar, Policy, Request as CookieReq};
use vela_net::Client;
use vela_platform::{KeyStore, Platform};
use vela_shield::Engine;
use vela_url::Url;
use zeroize::Zeroizing;

/// Perfil deste PC aberto.
pub const INIT_OK: i32 = 0;
/// O perfil era de outro PC/usuario: foi posto de lado e um novo foi criado.
pub const INIT_FOREIGN_LOCKED: i32 = 1;
/// O cofre do SO falhou: sessao so em memoria.
pub const INIT_MEMORY_ONLY: i32 = 2;
/// Navegacao privada (pedida pelo usuario).
pub const INIT_PRIVATE: i32 = -2;

pub struct Core {
    pub status: i32,
    pub client: Arc<Client>,
    platform: Platform,
    files: vela_vault::Vault,
    profile: Option<PathBuf>,
}

fn file_aad(name: &str) -> Vec<u8> {
    let mut a = b"vela-file/v1:".to_vec();
    a.extend_from_slice(name.as_bytes());
    a
}

fn valid_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 40 && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

impl Core {
    /// `profile` None = perfil efemero (nada no disco).
    pub fn init(profile: Option<&Path>) -> Option<Core> {
        let mut status = INIT_OK;
        let mut profile = profile.map(Path::to_path_buf);
        let mut platform = vela_platform::native(None);
        let mut key = None;
        if let Some(p) = &profile {
            let ks: &'static vela_platform::std_backend::ProfileKeyStore =
                Box::leak(Box::new(vela_platform::std_backend::ProfileKeyStore::new(p)));
            match ks.load_or_create(platform.entropy) {
                Ok(k) => {
                    if ks.quarantined().is_some() {
                        status = INIT_FOREIGN_LOCKED;
                    }
                    platform.keys = ks;
                    key = Some(k);
                }
                Err(_) => status = INIT_MEMORY_ONLY,
            }
        }
        if key.is_none() {
            profile = None; // nada sera lido nem gravado no disco
        }
        let key = match key {
            Some(k) => k,
            None => platform.keys.load_or_create(platform.entropy).ok()?,
        };
        let mut jar = CookieJar::new_protected(&key, &platform, Policy::default());
        let files = vela_vault::Vault::derive_in(&key, "profile-files", platform.secrets);
        drop(key);
        if let Some(p) = &profile {
            if let Ok(blob) = std::fs::read(p.join("cookies.vela")) {
                let _ = jar.import(&blob, platform.clock.unix_time()); // adulterado: comeca vazio
            }
        }
        let client = Arc::new(Client::new(jar, Engine::with_builtin(), platform.clock));
        Some(Core { status, client, platform, files, profile })
    }

    /// Grava `<perfil>/<name>.vela` cifrado. false sem perfil em disco.
    pub fn save(&self, name: &str, data: &[u8]) -> bool {
        let Some(p) = &self.profile else { return false };
        if !valid_name(name) {
            return false;
        }
        let Ok(sealed) = self.files.seal(self.platform.entropy, &file_aad(name), data) else { return false };
        vela_platform::std_backend::write_private_file(&p.join(format!("{name}.vela")), &sealed).is_ok()
    }

    /// Le um arquivo do perfil (None se nao existe, adulterado ou de outro PC).
    pub fn load(&self, name: &str) -> Option<Zeroizing<Vec<u8>>> {
        let p = self.profile.as_ref()?;
        if !valid_name(name) {
            return None;
        }
        let blob = std::fs::read(p.join(format!("{name}.vela"))).ok()?;
        self.files.open(&file_aad(name), &blob).ok()
    }

    /// Grava os cookies persistentes (cifrados).
    pub fn flush(&self) {
        let Some(p) = &self.profile else { return };
        let now = self.platform.clock.unix_time();
        if let Ok(blob) = self.client.with_jar(|j| j.export(now)) {
            let _ = vela_platform::std_backend::write_private_file(&p.join("cookies.vela"), &blob);
        }
    }

    fn cookie_req<R>(&self, url: &str, top: &str, f: impl FnOnce(&mut CookieJar, &CookieReq, i64) -> R) -> Option<R> {
        let u = Url::parse(url).ok()?;
        let top_host = Url::parse(top).map(|x| x.host).unwrap_or_else(|_| u.host.clone());
        let top_site = vela_url::site_of(&top_host);
        let now = self.platform.clock.unix_time();
        let req = CookieReq { url: &u, top_site, access: Access::Script };
        Some(self.client.with_jar(|j| f(j, &req, now)))
    }

    /// `document.cookie` (o pote nunca entrega HttpOnly ao JS).
    pub fn cookie_get(&self, url: &str, top: &str) -> String {
        self.cookie_req(url, top, |j, r, now| j.get(r, now).to_string()).unwrap_or_default()
    }
    pub fn cookie_set(&self, url: &str, top: &str, v: &str) {
        let _ = self.cookie_req(url, top, |j, r, now| j.set(r, v, now));
    }

    pub fn profile_path(&self) -> Option<&Path> {
        self.profile.as_deref()
    }
}

/// Pasta do perfil: %LOCALAPPDATA%\Vela\Perfil ou ~/.local/share/vela/perfil.
pub fn profile_dir() -> PathBuf {
    #[cfg(windows)]
    let dir = {
        let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        base.join("Vela").join("Perfil")
    };
    #[cfg(not(windows))]
    let dir = {
        let base = match std::env::var_os("XDG_DATA_HOME") {
            Some(x) if !x.is_empty() => PathBuf::from(x),
            _ => std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")).unwrap_or_else(|| PathBuf::from(".")),
        };
        base.join("vela").join("perfil")
    };
    let _ = std::fs::create_dir_all(&dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    dir
}
