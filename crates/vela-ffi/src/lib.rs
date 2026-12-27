//! API C do nucleo Rust do Vela (ver `include/vela_core.h`).
//!
//! O motor C legado chama estas funcoes de duas threads (principal e rede);
//! todo o estado fica atras de uma trava. Strings que podem conter segredos
//! (cabecalho `Cookie:`) sao devolvidas alocadas aqui e precisam voltar por
//! `vela_secret_free`, que apaga o conteudo antes de liberar.
#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

#[cfg(all(feature = "pulsar", not(feature = "std")))]
mod pulsar_rt;
mod spin;
pub mod tabs;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::{c_char, c_int, CStr};
use core::sync::atomic::{AtomicU64, Ordering};
use spin::SpinLock;
use vela_cookies::{Access, CookieJar, Policy, Request as CookieReq, ThirdParty};
use vela_platform::{KeyStore, Platform};
use vela_shield::{Engine, Request as ShieldReq, ResourceType};
use vela_url::Url;
use zeroize::Zeroize;

struct State {
    platform: Platform,
    jar: CookieJar,
    /// arquivos cifrados do perfil (historico...)
    files: vela_vault::Vault,
    shield: Engine,
    #[cfg(feature = "std")]
    profile: Option<std::path::PathBuf>,
}

static STATE: SpinLock<Option<State>> = SpinLock::new(None);
static BLOCKED: AtomicU64 = AtomicU64::new(0);

/// Pedido HTTP de subrecurso (imagem, script, CSS, fetch...).
pub const VELA_ACCESS_SUBRESOURCE: c_int = 0;
/// Navegacao da aba (documento de topo).
pub const VELA_ACCESS_NAVIGATION: c_int = 1;
/// `document.cookie`.
pub const VELA_ACCESS_SCRIPT: c_int = 2;
/// Somar ao acesso quando o metodo nao e GET/HEAD (POST...).
pub const VELA_ACCESS_UNSAFE_METHOD: c_int = 0x10;

unsafe fn cstr<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        return None;
    }
    CStr::from_ptr(p).to_str().ok()
}

fn access_of(a: c_int) -> Access {
    match a & 0x0f {
        VELA_ACCESS_SCRIPT => Access::Script,
        kind => Access::Http { top_level_nav: kind == VELA_ACCESS_NAVIGATION, safe_method: a & VELA_ACCESS_UNSAFE_METHOD == 0 },
    }
}

/// String C alocada aqui (liberar com `vela_secret_free`).
fn to_c(s: &str) -> *mut c_char {
    let mut v: Vec<u8> = Vec::with_capacity(s.len() + 1);
    v.extend_from_slice(s.as_bytes());
    v.retain(|&b| b != 0);
    v.push(0);
    let b = v.into_boxed_slice();
    Box::into_raw(b) as *mut c_char
}

#[cfg(feature = "std")]
fn cookies_path(p: &std::path::Path) -> std::path::PathBuf {
    p.join("cookies.vela")
}

/// Perfil aberto normalmente.
pub const VELA_INIT_OK: c_int = 0;
/// O perfil era de outro PC (outro TPM) ou de outro usuario: foi bloqueado
/// (movido para `bloqueado-<data>/`, intacto) e um perfil novo foi criado.
pub const VELA_INIT_FOREIGN_LOCKED: c_int = 1;
/// O cofre do SO falhou agora (ex.: TPM ocupado): esta sessao fica so em
/// memoria e nada no disco e tocado.
pub const VELA_INIT_MEMORY_ONLY: c_int = 2;

/// Inicia o nucleo. `profile_dir` NULL = perfil efemero (navegacao privada:
/// chave so em memoria, nada no disco). Devolve `VELA_INIT_*` (>= 0) ou -1.
///
/// # Safety
/// `profile_dir` e NULL ou uma string C valida.
#[no_mangle]
pub unsafe extern "C" fn vela_core_init(profile_dir: *const c_char) -> c_int {
    let _ = profile_dir;
    #[allow(unused_mut)]
    let mut status = VELA_INIT_OK;

    #[cfg(feature = "std")]
    let (platform, profile, key) = {
        let mut profile = cstr(profile_dir).map(std::path::PathBuf::from);
        // sem perfil: chave efemera; com perfil: chave presa a este PC/usuario
        let mut platform = vela_platform::native(None);
        let mut key = None;
        if let Some(p) = &profile {
            let ks: &'static vela_platform::std_backend::ProfileKeyStore =
                Box::leak(Box::new(vela_platform::std_backend::ProfileKeyStore::new(p)));
            match ks.load_or_create(platform.entropy) {
                Ok(k) => {
                    if ks.quarantined().is_some() {
                        status = VELA_INIT_FOREIGN_LOCKED;
                    }
                    platform.keys = ks;
                    key = Some(k);
                }
                Err(_) => status = VELA_INIT_MEMORY_ONLY,
            }
        }
        if key.is_none() {
            profile = None; // nada sera lido nem gravado no disco
        }
        let key = match key {
            Some(k) => k,
            None => match platform.keys.load_or_create(platform.entropy) {
                Ok(k) => k,
                Err(_) => return -1,
            },
        };
        (platform, profile, key)
    };
    #[cfg(not(feature = "std"))]
    let (platform, key) = {
        let platform = vela_platform::native();
        let key = match platform.keys.load_or_create(platform.entropy) {
            Ok(k) => k,
            Err(_) => return -1,
        };
        (platform, key)
    };

    // chaves em paginas travadas e sem acesso fora do uso
    #[allow(unused_mut)]
    let mut jar = CookieJar::new_protected(&key, &platform, Policy::default());
    let files = vela_vault::Vault::derive_in(&key, "profile-files", platform.secrets);
    drop(key);
    #[cfg(feature = "std")]
    if let Some(p) = &profile {
        if let Ok(blob) = std::fs::read(cookies_path(p)) {
            // adulterado: comeca vazio
            let _ = jar.import(&blob, platform.clock.unix_time());
        }
    }
    let state = State {
        platform,
        jar,
        files,
        shield: Engine::with_builtin(),
        #[cfg(feature = "std")]
        profile,
    };
    *STATE.lock() = Some(state);
    status
}

/// Nome de arquivo de perfil aceito: `[a-z0-9_-]{1,40}`.
fn valid_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 40 && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn file_aad(name: &str) -> Vec<u8> {
    let mut a = b"vela-file/v1:".to_vec();
    a.extend_from_slice(name.as_bytes());
    a
}

/// Grava `data` cifrado em `<perfil>/<name>.vela` (historico, sessoes de
/// abas...). Preso a chave deste PC/usuario como os cookies. 0 = ok;
/// -1 sem perfil em disco (navegacao privada / Pulsar) ou erro.
///
/// # Safety
/// `name` e uma string C valida; `data` aponta para `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn vela_profile_save(name: *const c_char, data: *const u8, len: usize) -> c_int {
    let Some(n) = cstr(name).filter(|n| valid_name(n)) else { return -1 };
    if data.is_null() && len > 0 {
        return -1;
    }
    let bytes = if len == 0 { &[][..] } else { core::slice::from_raw_parts(data, len) };
    let g = STATE.lock();
    let Some(st) = g.as_ref() else { return -1 };
    #[cfg(feature = "std")]
    if let Some(p) = &st.profile {
        let Ok(sealed) = st.files.seal(st.platform.entropy, &file_aad(n), bytes) else { return -1 };
        let path = p.join(format!("{n}.vela"));
        return if vela_platform::std_backend::write_private_file(&path, &sealed).is_ok() { 0 } else { -1 };
    }
    let _ = (st, bytes, n);
    -1
}

/// Le `<perfil>/<name>.vela`. NULL se nao existe, se foi adulterado ou se
/// e de outro PC. Liberar com `vela_buffer_free(p, *out_len)`.
///
/// # Safety
/// `name` e uma string C valida; `out_len` e valido para escrita.
#[no_mangle]
pub unsafe extern "C" fn vela_profile_load(name: *const c_char, out_len: *mut usize) -> *mut u8 {
    if out_len.is_null() {
        return core::ptr::null_mut();
    }
    *out_len = 0;
    let Some(n) = cstr(name).filter(|n| valid_name(n)) else { return core::ptr::null_mut() };
    let g = STATE.lock();
    let Some(st) = g.as_ref() else { return core::ptr::null_mut() };
    #[cfg(feature = "std")]
    if let Some(p) = &st.profile {
        let Ok(blob) = std::fs::read(p.join(format!("{n}.vela"))) else { return core::ptr::null_mut() };
        let Ok(plain) = st.files.open(&file_aad(n), &blob) else { return core::ptr::null_mut() };
        let b: Box<[u8]> = plain.to_vec().into_boxed_slice();
        *out_len = b.len();
        return Box::into_raw(b) as *mut u8;
    }
    let _ = (st, n);
    core::ptr::null_mut()
}

/// Apaga e libera um buffer de `vela_profile_load`.
///
/// # Safety
/// `p`/`len` vieram de `vela_profile_load` (ou `p` e NULL).
#[no_mangle]
pub unsafe extern "C" fn vela_buffer_free(p: *mut u8, len: usize) {
    if p.is_null() {
        return;
    }
    let mut b: Box<[u8]> = Box::from_raw(core::ptr::slice_from_raw_parts_mut(p, len));
    b.zeroize();
}

/// Grava os cookies persistentes (cifrados). Devolve 0 em sucesso.
#[no_mangle]
pub extern "C" fn vela_core_flush() -> c_int {
    let g = STATE.lock();
    let Some(st) = g.as_ref() else { return -1 };
    #[cfg(feature = "std")]
    if let Some(p) = &st.profile {
        let Ok(blob) = st.jar.export(st.platform.clock.unix_time()) else { return -1 };
        if vela_platform::std_backend::write_private_file(&cookies_path(p), &blob).is_err() {
            return -1;
        }
    }
    let _ = st;
    0
}

/// Fim da sessao: grava, descarta cookies de sessao e libera tudo.
#[no_mangle]
pub extern "C" fn vela_core_shutdown() {
    vela_core_flush();
    *STATE.lock() = None;
}

/// Cabecalho `Cookie:` (sem o nome) para `url` dentro da aba em `top_url`.
/// Devolve NULL se nao ha cookies. Liberar com `vela_secret_free`.
///
/// # Safety
/// `url` e `top_url` sao strings C validas.
#[no_mangle]
pub unsafe extern "C" fn vela_cookies_get(url: *const c_char, top_url: *const c_char, access: c_int) -> *mut c_char {
    let (Some(u), Some(t)) = (cstr(url), cstr(top_url)) else { return core::ptr::null_mut() };
    let Ok(u) = Url::parse(u) else { return core::ptr::null_mut() };
    let top_host = Url::parse(t).map(|x| x.host).unwrap_or_else(|_| u.host.clone());
    let top_site = vela_url::site_of(&top_host);
    let mut g = STATE.lock();
    let Some(st) = g.as_mut() else { return core::ptr::null_mut() };
    let now = st.platform.clock.unix_time();
    let req = CookieReq { url: &u, top_site, access: access_of(access) };
    let v = st.jar.get(&req, now);
    if v.is_empty() {
        core::ptr::null_mut()
    } else {
        to_c(&v)
    }
}

/// Aplica um `Set-Cookie` (ou atribuicao a `document.cookie`). 0 = aceito;
/// positivo = recusado (motivo em `VELA_COOKIE_*` no cabecalho).
///
/// # Safety
/// Strings C validas.
#[no_mangle]
pub unsafe extern "C" fn vela_cookies_set(url: *const c_char, top_url: *const c_char, access: c_int, header: *const c_char) -> c_int {
    let (Some(u), Some(t), Some(h)) = (cstr(url), cstr(top_url), cstr(header)) else { return 1 };
    let Ok(u) = Url::parse(u) else { return 1 };
    let top_host = Url::parse(t).map(|x| x.host).unwrap_or_else(|_| u.host.clone());
    let top_site = vela_url::site_of(&top_host);
    let mut g = STATE.lock();
    let Some(st) = g.as_mut() else { return 1 };
    let now = st.platform.clock.unix_time();
    let req = CookieReq { url: &u, top_site, access: access_of(access) };
    match st.jar.set(&req, h, now) {
        Ok(()) => 0,
        Err(e) => e as c_int + 1,
    }
}

/// Endurece o processo contra outros programas do mesmo usuario (leitura
/// de memoria, injecao de DLL/thread, core dumps). Chame no inicio do
/// `main`, antes de criar threads. Devolve quantas protecoes foram aplicadas.
#[no_mangle]
pub extern "C" fn vela_core_harden() -> c_int {
    #[cfg(feature = "std")]
    {
        vela_platform::harden::harden_process().iter().filter(|m| m.applied).count() as c_int
    }
    #[cfg(not(feature = "std"))]
    {
        0
    }
}

/// "Manter conectado" (1) ou nao (0) neste site. Sem isso, cookies de
/// sessao/login nunca vao para o disco.
///
/// # Safety
/// `site` e uma string C valida.
#[no_mangle]
pub unsafe extern "C" fn vela_cookies_remember_site(site: *const c_char, on: c_int) {
    let Some(s) = cstr(site) else { return };
    if let Some(st) = STATE.lock().as_mut() {
        st.jar.remember_site(s, on != 0);
    }
}

/// Politica de cookies de terceiros: 0 particionar (padrao), 1 bloquear, 2 permitir.
#[no_mangle]
pub extern "C" fn vela_cookies_set_third_party(mode: c_int) {
    let mut g = STATE.lock();
    if let Some(st) = g.as_mut() {
        let third_party = match mode {
            1 => ThirdParty::Block,
            2 => ThirdParty::Allow,
            _ => ThirdParty::Partition,
        };
        st.jar.set_policy(Policy { third_party, ..st.jar.policy().clone() });
    }
}

/// Esquece todos os cookies de um site (e os de terceiros gravados nele).
///
/// # Safety
/// `site` e uma string C valida.
#[no_mangle]
pub unsafe extern "C" fn vela_cookies_clear_site(site: *const c_char) {
    let Some(s) = cstr(site) else { return };
    if let Some(st) = STATE.lock().as_mut() {
        st.jar.clear_site(vela_url::site_of(s));
    }
}

/// Apaga e libera uma string devolvida pelo nucleo.
///
/// # Safety
/// `p` veio de `vela_cookies_get`/`vela_shield_clean_url` (ou e NULL) e nao
/// foi liberado antes.
#[no_mangle]
pub unsafe extern "C" fn vela_secret_free(p: *mut c_char) {
    if p.is_null() {
        return;
    }
    let len = CStr::from_ptr(p).to_bytes_with_nul().len();
    let mut b: Box<[u8]> = Box::from_raw(core::ptr::slice_from_raw_parts_mut(p as *mut u8, len));
    b.zeroize();
}

/// O Shield bloqueia este pedido? 1 = bloquear, 0 = seguir.
/// `rtype`: ver `VELA_RT_*` no cabecalho.
///
/// # Safety
/// Strings C validas.
#[no_mangle]
pub unsafe extern "C" fn vela_shield_check(url: *const c_char, top_url: *const c_char, rtype: c_int) -> c_int {
    let (Some(us), Some(t)) = (cstr(url), cstr(top_url)) else { return 0 };
    let Ok(u) = Url::parse(us) else { return 0 };
    let top_host: String = Url::parse(t).map(|x| x.host).unwrap_or_else(|_| u.host.clone());
    let g = STATE.lock();
    let Some(st) = g.as_ref() else { return 0 };
    let req = ShieldReq { url: us, host: &u.host, top_host: &top_host, rtype: ResourceType::from_u8(rtype as u8) };
    if st.shield.check(&req).blocked() {
        BLOCKED.fetch_add(1, Ordering::Relaxed);
        1
    } else {
        0
    }
}

/// Total de pedidos bloqueados desde o inicio.
#[no_mangle]
pub extern "C" fn vela_shield_blocked_count() -> u64 {
    BLOCKED.load(Ordering::Relaxed)
}

/// Soma uma lista de filtros (EasyList, EasyPrivacy, hosts). Devolve o
/// numero de regras de rede aceitas.
///
/// # Safety
/// `text` aponta para `len` bytes UTF-8.
#[no_mangle]
pub unsafe extern "C" fn vela_shield_add_list(text: *const c_char, len: usize) -> c_int {
    if text.is_null() {
        return 0;
    }
    let bytes = core::slice::from_raw_parts(text as *const u8, len);
    let Ok(s) = core::str::from_utf8(bytes) else { return 0 };
    match STATE.lock().as_mut() {
        Some(st) => st.shield.add_list(s).network as c_int,
        None => 0,
    }
}

/// Liga (1) ou pausa (0) o Shield num site.
///
/// # Safety
/// `site` e uma string C valida.
#[no_mangle]
pub unsafe extern "C" fn vela_shield_set_site(site: *const c_char, enabled: c_int) {
    let Some(s) = cstr(site) else { return };
    if let Some(st) = STATE.lock().as_mut() {
        st.shield.set_paused(vela_url::site_of(s), enabled == 0);
    }
}

/// URL sem parametros de rastreamento, ou NULL se nada mudou.
/// Liberar com `vela_secret_free`.
///
/// # Safety
/// `url` e uma string C valida.
#[no_mangle]
pub unsafe extern "C" fn vela_shield_clean_url(url: *const c_char) -> *mut c_char {
    match cstr(url).and_then(vela_shield::clean_url) {
        Some(c) => to_c(&c),
        None => core::ptr::null_mut(),
    }
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::*;
    use std::ffi::CString;

    fn c(s: &str) -> CString {
        CString::new(s).unwrap()
    }

    #[test]
    fn end_to_end_through_c_api() {
        // sem TPM: o teste nao pode criar nem mexer na chave real do usuario
        std::env::set_var("VELA_NO_TPM", "1");
        let dir = std::env::temp_dir().join(format!("vela-ffi-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pd = c(dir.to_str().unwrap());
        unsafe {
            assert_eq!(vela_core_init(pd.as_ptr()), VELA_INIT_OK);
            let u = c("https://banco.com.br/conta");
            let h = c("sid=XYZ; Secure; HttpOnly; Max-Age=3600; Path=/");
            assert_eq!(vela_cookies_set(u.as_ptr(), u.as_ptr(), VELA_ACCESS_NAVIGATION, h.as_ptr()), 0);
            let got = vela_cookies_get(u.as_ptr(), u.as_ptr(), VELA_ACCESS_SUBRESOURCE);
            assert_eq!(CStr::from_ptr(got).to_str().unwrap(), "sid=XYZ");
            vela_secret_free(got);
            // o JavaScript nao ve o cookie HttpOnly
            assert!(vela_cookies_get(u.as_ptr(), u.as_ptr(), VELA_ACCESS_SCRIPT).is_null());

            let tr = c("https://www.google-analytics.com/analytics.js");
            assert_eq!(vela_shield_check(tr.as_ptr(), u.as_ptr(), 4), 1);
            assert_eq!(vela_shield_check(u.as_ptr(), u.as_ptr(), 1), 0);
            assert!(vela_shield_blocked_count() >= 1);

            let dirty = c("https://loja.com/?utm_source=x&id=1");
            let clean = vela_shield_clean_url(dirty.as_ptr());
            assert_eq!(CStr::from_ptr(clean).to_str().unwrap(), "https://loja.com/?id=1");
            vela_secret_free(clean);

            vela_core_shutdown();
            // o arquivo de cookies nao contem o valor em claro
            let blob = std::fs::read(dir.join("cookies.vela")).unwrap();
            assert!(!blob.windows(3).any(|w| w == b"XYZ"));

            // cookie de sessao (HttpOnly) nao foi para o disco
            assert_eq!(vela_core_init(pd.as_ptr()), VELA_INIT_OK);
            assert!(vela_cookies_get(u.as_ptr(), u.as_ptr(), VELA_ACCESS_SUBRESOURCE).is_null());
            // "manter conectado": agora sim ele sobrevive a reabertura
            let site = c("banco.com.br");
            vela_cookies_remember_site(site.as_ptr(), 1);
            assert_eq!(vela_cookies_set(u.as_ptr(), u.as_ptr(), VELA_ACCESS_NAVIGATION, h.as_ptr()), 0);
            vela_core_shutdown();
            assert_eq!(vela_core_init(pd.as_ptr()), VELA_INIT_OK);
            let got = vela_cookies_get(u.as_ptr(), u.as_ptr(), VELA_ACCESS_SUBRESOURCE);
            assert_eq!(CStr::from_ptr(got).to_str().unwrap(), "sid=XYZ");
            vela_secret_free(got);
            // arquivos cifrados do perfil (historico)
            let hn = c("historico");
            let hist = b"https://banco.com.br/conta\tBanco";
            assert_eq!(vela_profile_save(hn.as_ptr(), hist.as_ptr(), hist.len()), 0);
            let raw = std::fs::read(dir.join("historico.vela")).unwrap();
            assert!(!raw.windows(5).any(|w| w == b"banco"), "historico cifrado no disco");
            let mut n = 0usize;
            let back = vela_profile_load(hn.as_ptr(), &mut n);
            assert_eq!(std::slice::from_raw_parts(back, n), hist);
            vela_buffer_free(back, n);
            let bad = c("../fora");
            assert_eq!(vela_profile_save(bad.as_ptr(), hist.as_ptr(), hist.len()), -1, "nome com caminho recusado");
            vela_core_shutdown();
            vela_platform::std_backend::ProfileKeyStore::new(&dir).forget(); /* so o arquivo: a chave do TPM e de todos */
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
