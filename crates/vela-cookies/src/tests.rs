use super::*;
use core::sync::atomic::{AtomicU64, Ordering};
use vela_platform::PlatformError;

struct TestEntropy(AtomicU64);
impl Entropy for TestEntropy {
    fn fill(&self, out: &mut [u8]) -> Result<(), PlatformError> {
        for chunk in out.chunks_mut(8) {
            let v = self.0.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed).to_le_bytes();
            chunk.copy_from_slice(&v[..chunk.len()]);
        }
        Ok(())
    }
}
static ENT: TestEntropy = TestEntropy(AtomicU64::new(1));

const NOW: i64 = 1_800_000_000;

fn jar() -> CookieJar {
    CookieJar::new(&zeroize::Zeroizing::new([42u8; 32]), &ENT, Policy::default())
}
fn url(s: &str) -> Url {
    Url::parse(s).unwrap()
}
fn http<'a>(u: &'a Url, top: &'a str) -> Request<'a> {
    Request { url: u, top_site: top, access: Access::Http { top_level_nav: false, safe_method: true } }
}
fn nav<'a>(u: &'a Url, top: &'a str) -> Request<'a> {
    Request { url: u, top_site: top, access: Access::Http { top_level_nav: true, safe_method: true } }
}
fn script<'a>(u: &'a Url) -> Request<'a> {
    Request { url: u, top_site: u.site(), access: Access::Script }
}

#[test]
fn basic_set_and_get() {
    let mut j = jar();
    let u = url("https://www.example.com/conta/perfil");
    j.set(&http(&u, "example.com"), "a=1", NOW).unwrap();
    j.set(&http(&u, "example.com"), "b=2; Path=/", NOW).unwrap();
    // a: default-path /conta (mais longo primeiro)
    assert_eq!(&*j.get(&http(&u, "example.com"), NOW), "a=1; b=2");
    let other = url("https://www.example.com/");
    assert_eq!(&*j.get(&http(&other, "example.com"), NOW), "b=2");
}

#[test]
fn values_are_never_stored_in_clear() {
    let mut j = jar();
    let u = url("https://banco.com.br/");
    j.set(&http(&u, "banco.com.br"), "SESSAO=segredo-super-secreto; Secure; HttpOnly; Max-Age=3600", NOW).unwrap();
    for c in &j.cookies {
        assert!(!c.sealed.windows(6).any(|w| w == b"segred"));
    }
    let blob = j.export(NOW).unwrap();
    assert!(!blob.windows(6).any(|w| w == b"segred"));
    assert!(!blob.windows(6).any(|w| w == b"SESSAO"), "nem o nome aparece no arquivo");
}

#[test]
fn http_only_is_hidden_from_script() {
    let mut j = jar();
    let u = url("https://app.com/");
    j.set(&http(&u, "app.com"), "sid=X; HttpOnly; Secure", NOW).unwrap();
    j.set(&http(&u, "app.com"), "tema=escuro", NOW).unwrap();
    assert_eq!(&*j.get(&script(&u), NOW), "tema=escuro");
    // o script nao cria nem sobrescreve cookie HttpOnly
    assert_eq!(j.set(&script(&u), "sid=roubado", NOW), Err(Rejected::OverwriteHttpOnly));
    assert_eq!(j.set(&script(&u), "x=1; HttpOnly", NOW), Err(Rejected::HttpOnlyFromScript));
    assert_eq!(&*j.get(&http(&u, "app.com"), NOW), "sid=X; tema=escuro");
}

#[test]
fn secure_only_over_https() {
    let mut j = jar();
    let s = url("https://loja.com/");
    let p = url("http://loja.com/");
    j.set(&http(&s, "loja.com"), "s=1; Secure", NOW).unwrap();
    assert_eq!(&*j.get(&http(&p, "loja.com"), NOW), "");
    assert_eq!(j.set(&http(&p, "loja.com"), "t=1; Secure", NOW), Err(Rejected::SecureOnInsecureOrigin));
    // http nao sombreia um cookie Secure de mesmo nome
    assert_eq!(j.set(&http(&p, "loja.com"), "s=falso", NOW), Err(Rejected::WouldShadowSecure));
}

#[test]
fn public_suffix_and_foreign_domains_rejected() {
    let mut j = jar();
    let u = url("https://loja.com.br/");
    assert_eq!(j.set(&http(&u, "loja.com.br"), "a=1; Domain=com.br", NOW), Err(Rejected::PublicSuffix));
    assert_eq!(j.set(&http(&u, "loja.com.br"), "a=1; Domain=outra.com.br", NOW), Err(Rejected::ForeignDomain));
    j.set(&http(&u, "loja.com.br"), "a=1; Domain=loja.com.br", NOW).unwrap();
    let sub = url("https://www.loja.com.br/");
    assert_eq!(&*j.get(&http(&sub, "loja.com.br"), NOW), "a=1");
}

#[test]
fn third_party_cookies_are_partitioned() {
    let mut j = jar();
    let tracker = url("https://pixel.tracker.net/p.gif");
    // dentro do site A
    j.set(&http(&tracker, "a.com"), "uid=111; SameSite=None; Secure", NOW).unwrap();
    assert_eq!(&*j.get(&http(&tracker, "a.com"), NOW), "uid=111");
    // o mesmo rastreador dentro do site B nao ve o uid de A
    assert_eq!(&*j.get(&http(&tracker, "b.com"), NOW), "");
    // nem visitando o proprio rastreador
    assert_eq!(&*j.get(&nav(&tracker, "tracker.net"), NOW), "");
    // terceiro com SameSite padrao (Lax) nao grava
    assert_eq!(j.set(&http(&tracker, "a.com"), "z=1", NOW), Err(Rejected::CrossSiteSameSite));

    j.set_policy(Policy { third_party: ThirdParty::Block, ..Policy::default() });
    assert_eq!(j.set(&http(&tracker, "a.com"), "uid=2; SameSite=None; Secure", NOW), Err(Rejected::ThirdPartyBlocked));
    assert_eq!(&*j.get(&http(&tracker, "a.com"), NOW), "");
}

#[test]
fn same_site_rules_on_send() {
    let mut j = jar();
    let u = url("https://rede.social/");
    j.set(&http(&u, "rede.social"), "strict=1; SameSite=Strict", NOW).unwrap();
    j.set(&http(&u, "rede.social"), "lax=1", NOW).unwrap();
    j.set(&http(&u, "rede.social"), "none=1; SameSite=None; Secure", NOW).unwrap();
    // subrecurso vindo de outro site: so None (e o pote nao e o particionado,
    // entao nem esse sai com a politica Partition)
    j.set_policy(Policy { third_party: ThirdParty::Allow, ..Policy::default() });
    assert_eq!(&*j.get(&http(&u, "outro.com"), NOW), "none=1");
    // navegacao de topo GET vinda de outro site: Lax + None
    let r = Request { url: &u, top_site: "outro.com", access: Access::Http { top_level_nav: true, safe_method: true } };
    assert_eq!(&*j.get(&r, NOW), "lax=1; none=1");
    // POST de outro site: so None (protecao contra CSRF)
    let r = Request { url: &u, top_site: "outro.com", access: Access::Http { top_level_nav: true, safe_method: false } };
    assert_eq!(&*j.get(&r, NOW), "none=1");
    assert_eq!(j.set(&http(&u, "rede.social"), "n=1; SameSite=None", NOW), Err(Rejected::SameSiteNoneWithoutSecure));
}

#[test]
fn prefixes() {
    let mut j = jar();
    let u = url("https://cofre.io/x/y");
    assert_eq!(j.set(&http(&u, "cofre.io"), "__Host-a=1; Secure", NOW), Err(Rejected::PrefixViolation)); // path padrao /x
    assert_eq!(j.set(&http(&u, "cofre.io"), "__Host-a=1; Secure; Path=/; Domain=cofre.io", NOW), Err(Rejected::PrefixViolation));
    j.set(&http(&u, "cofre.io"), "__Host-a=1; Secure; Path=/", NOW).unwrap();
    assert_eq!(j.set(&http(&u, "cofre.io"), "__Secure-b=1", NOW), Err(Rejected::PrefixViolation));
    j.set(&http(&u, "cofre.io"), "__secure-b=1; Secure", NOW).unwrap();
}

#[test]
fn expiry_and_deletion() {
    let mut j = jar();
    let u = url("https://x.com/");
    let r = http(&u, "x.com");
    j.set(&r, "a=1; Max-Age=10", NOW).unwrap();
    j.set(&r, "b=1; Expires=Thu, 01 Jan 2099 00:00:00 GMT", NOW).unwrap();
    assert_eq!(&*j.get(&r, NOW + 5), "a=1; b=1");
    assert_eq!(&*j.get(&r, NOW + 11), "b=1");
    // validade limitada a 400 dias
    assert!(j.list().iter().all(|c| c.expires.unwrap() <= NOW + 400 * 86400));
    j.set(&r, "b=; Max-Age=0", NOW).unwrap();
    assert_eq!(&*j.get(&r, NOW), "a=1");
}

#[test]
fn path_matching() {
    assert!(path_match("/foo", "/foo"));
    assert!(path_match("/foo/bar", "/foo"));
    assert!(path_match("/foo/bar", "/foo/"));
    assert!(!path_match("/foobar", "/foo"));
    assert!(path_match("/", "/"));
    assert_eq!(default_path("/a/b/c"), "/a/b");
    assert_eq!(default_path("/a"), "/");
}

#[test]
fn export_import_roundtrip_and_tamper() {
    let mut j = jar();
    let u = url("https://site.org/");
    j.set(&http(&u, "site.org"), "persist=1; Max-Age=1000", NOW).unwrap();
    j.set(&http(&u, "site.org"), "sid=segredo; HttpOnly; Max-Age=1000", NOW).unwrap();
    j.set(&http(&u, "site.org"), "sessao=1", NOW).unwrap();
    let blob = j.export(NOW).unwrap();

    let mut k = jar();
    assert_eq!(k.import(&blob, NOW).unwrap(), 1);
    assert_eq!(&*k.get(&http(&u, "site.org"), NOW), "persist=1");

    let mut bad = blob.clone();
    bad[40] ^= 0x80;
    assert_eq!(k.import(&bad, NOW), Err(StoreError::Tampered));

    // outra chave mestra (outro perfil/maquina) nao abre o arquivo
    let mut other = CookieJar::new(&zeroize::Zeroizing::new([1u8; 32]), &ENT, Policy::default());
    assert_eq!(other.import(&blob, NOW), Err(StoreError::Tampered));
}

#[test]
fn limits_evict_least_recently_used() {
    let mut j = jar();
    j.set_policy(Policy { max_per_site: 3, ..Policy::default() });
    let u = url("https://muitos.com/");
    for (i, name) in ["a", "b", "c", "d"].iter().enumerate() {
        let mut h = String::from(*name);
        h.push_str("=1");
        j.set(&http(&u, "muitos.com"), &h, NOW + i as i64).unwrap();
    }
    assert_eq!(&*j.get(&http(&u, "muitos.com"), NOW + 10), "b=1; c=1; d=1");
}

#[test]
fn clear_site_removes_own_and_partitioned() {
    let mut j = jar();
    let a = url("https://a.com/");
    let t = url("https://t.net/");
    j.set(&http(&a, "a.com"), "x=1", NOW).unwrap();
    j.set(&http(&t, "a.com"), "y=1; SameSite=None; Secure", NOW).unwrap();
    j.set(&http(&t, "t.net"), "z=1", NOW).unwrap();
    j.clear_site("a.com");
    assert_eq!(j.len(), 1);
}

#[test]
fn session_cookies_stay_off_disk_unless_remembered() {
    let mut j = jar();
    let u = url("https://banco.com.br/");
    let r = http(&u, "banco.com.br");
    j.set(&r, "SESSAO=abc; HttpOnly; Secure; Max-Age=86400", NOW).unwrap();
    j.set(&r, "auth_token=xyz; Secure; Max-Age=86400", NOW).unwrap();
    j.set(&r, "__Host-id=1; Secure; Path=/; Max-Age=86400", NOW).unwrap();
    j.set(&r, "tema=escuro; Max-Age=86400", NOW).unwrap();
    // em memoria, tudo funciona
    assert_eq!(j.get(&r, NOW).split("; ").count(), 4);

    let mut k = jar();
    k.import(&j.export(NOW).unwrap(), NOW).unwrap();
    assert_eq!(&*k.get(&r, NOW), "tema=escuro", "so o cookie nao sensivel vai para o disco");

    j.remember_site("www.banco.com.br", true);
    let mut k = jar();
    k.import(&j.export(NOW).unwrap(), NOW).unwrap();
    assert_eq!(k.get(&r, NOW).split("; ").count(), 4, "site lembrado: sessao gravada");
    assert_eq!(k.remembered_sites(), ["banco.com.br"]);

    j.set_policy(Policy { persist_sessions: SessionPersistence::Never, ..Policy::default() });
    let mut k = jar();
    k.import(&j.export(NOW).unwrap(), NOW).unwrap();
    assert_eq!(&*k.get(&r, NOW), "tema=escuro");
}
