//! Pote de cookies do Vela.
//!
//! Tres defesas contra roubo de sessao, em camadas:
//!
//! 1. **Valor sempre cifrado.** Cada valor e guardado com XChaCha20-Poly1305
//!    (chave derivada da mestra do perfil) e amarrado por AAD ao seu
//!    dominio/caminho/nome/particao. Em claro ele so existe durante a montagem
//!    do cabecalho `Cookie:` (ou do `document.cookie`), num buffer que se
//!    apaga sozinho. No disco o pote inteiro e cifrado de novo e a chave
//!    mestra fica com o SO (DPAPI no Windows). Copiar o arquivo do perfil para
//!    outra maquina nao entrega nenhum cookie.
//! 2. **Regras da RFC 6265bis aplicadas com rigor.** `HttpOnly` nunca chega ao
//!    JavaScript (XSS nao le o cookie de sessao), `Secure` so trafega em
//!    HTTPS, `SameSite=Lax` e o padrao, prefixos `__Host-`/`__Secure-`, sem
//!    cookies em sufixos publicos (`Domain=com.br` e recusado), validade
//!    maxima de 400 dias.
//! 3. **Cookies de terceiros particionados por site** (como a Total Cookie
//!    Protection do Firefox): o cookie que um rastreador grava dentro do site A
//!    nao existe quando o mesmo rastreador aparece no site B.
#![no_std]

extern crate alloc;

pub mod date;
pub mod parse;
mod store;

use alloc::string::String;
use alloc::vec::Vec;
use vela_platform::{Entropy, MasterKey, Platform};
use vela_url::{domain_match, is_ip, is_public_suffix, is_secure_context, Url};
use zeroize::Zeroizing;

pub use parse::{parse_set_cookie, SameSite, SetCookie};
pub use store::StoreError;

pub use vela_vault::Vault;

/// O que fazer com cookies de terceiros (pedido de um site diferente do da aba).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThirdParty {
    /// Guardados num pote separado por site de topo (padrao).
    Partition,
    /// Nunca gravados nem enviados.
    Block,
    /// Compartilhados entre sites (comportamento antigo; nao recomendado).
    Allow,
}

/// Quais cookies de sessao/login podem ir para o disco.
///
/// O arquivo de cookies e o alvo numero 1 de infostealers: um backdoor do
/// mesmo usuario copia o arquivo e pede ao SO (DPAPI) para decifrar a chave.
/// Cookie que nunca foi gravado nao pode ser copiado do disco.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionPersistence {
    /// Sessoes so na memoria protegida; ao fechar o navegador, sai de todos os sites.
    Never,
    /// So nos sites que o usuario marcou como "manter conectado" (padrao).
    RememberedSites,
    /// Como os outros navegadores (menos seguro).
    Always,
}

#[derive(Debug, Clone)]
pub struct Policy {
    pub third_party: ThirdParty,
    pub persist_sessions: SessionPersistence,
    /// Validade maxima, em segundos (RFC 6265bis: 400 dias).
    pub max_age_cap: i64,
    pub max_per_site: usize,
    pub max_total: usize,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            third_party: ThirdParty::Partition,
            persist_sessions: SessionPersistence::RememberedSites,
            max_age_cap: 400 * 86400,
            max_per_site: 180,
            max_total: 3000,
        }
    }
}

/// Quem pede os cookies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Pedido HTTP. `top_level_nav`: navegacao da aba (nao subrecurso);
    /// `safe_method`: GET/HEAD.
    Http { top_level_nav: bool, safe_method: bool },
    /// `document.cookie` (nunca ve `HttpOnly`).
    Script,
}

/// Contexto de um pedido.
#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    pub url: &'a Url,
    /// Site (eTLD+1) do documento de topo da aba.
    pub top_site: &'a str,
    pub access: Access,
}

impl Request<'_> {
    fn same_site(&self) -> bool {
        self.url.site() == self.top_site
    }
    fn is_script(&self) -> bool {
        matches!(self.access, Access::Script)
    }
}

/// Por que um `Set-Cookie` foi ignorado (para o log e para testes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejected {
    Malformed,
    HttpOnlyFromScript,
    ForeignDomain,
    PublicSuffix,
    SecureOnInsecureOrigin,
    SameSiteNoneWithoutSecure,
    CrossSiteSameSite,
    ThirdPartyBlocked,
    PrefixViolation,
    WouldShadowSecure,
    OverwriteHttpOnly,
    Crypto,
}

#[derive(Clone)]
struct Stored {
    name: String,
    /// nonce || cifrado || etiqueta
    sealed: Vec<u8>,
    domain: String,
    host_only: bool,
    path: String,
    /// `None` = cookie de sessao (nunca vai para o disco).
    expires: Option<i64>,
    secure: bool,
    http_only: bool,
    same_site: SameSite,
    /// Site de topo, para cookies de terceiros particionados.
    partition: Option<String>,
    created: i64,
    seq: u64,
    last_access: i64,
}

impl Stored {
    fn aad(&self) -> Vec<u8> {
        cookie_aad(&self.domain, self.host_only, &self.path, &self.name, self.partition.as_deref())
    }
    fn same_key(&self, o: &Stored) -> bool {
        self.name == o.name
            && self.domain == o.domain
            && self.host_only == o.host_only
            && self.path == o.path
            && self.partition == o.partition
    }
    /// Cookie de sessao/login? `HttpOnly`, prefixos de seguranca ou nomes
    /// tipicos de sessao. Esses nao vao para o disco (ver `SessionPersistence`).
    pub(crate) fn sensitive(&self) -> bool {
        if self.http_only {
            return true;
        }
        let n = self.name.to_ascii_lowercase();
        n.starts_with("__host-")
            || n.starts_with("__secure-")
            || ["sess", "sid", "auth", "token", "jwt", "login", "logged", "csrf", "xsrf", "remember"].iter().any(|k| n.contains(k))
    }

    fn expired(&self, now: i64) -> bool {
        matches!(self.expires, Some(t) if t <= now)
    }
}

fn cookie_aad(domain: &str, host_only: bool, path: &str, name: &str, partition: Option<&str>) -> Vec<u8> {
    let mut a = Vec::with_capacity(32 + domain.len() + path.len() + name.len());
    a.extend_from_slice(b"vela-cookie/v1\0");
    for part in [domain, if host_only { "h" } else { "d" }, path, name, partition.unwrap_or("")] {
        a.extend_from_slice(part.as_bytes());
        a.push(0);
    }
    a
}

/// Metadados de um cookie para a interface (sem o valor).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CookieInfo {
    pub name: String,
    pub domain: String,
    pub path: String,
    pub expires: Option<i64>,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: SameSite,
    pub partition: Option<String>,
    /// Cookie de sessao/login (nao vai para o disco, salvo sites lembrados).
    pub sensitive: bool,
}

pub struct CookieJar {
    vault: Vault,
    entropy: &'static dyn Entropy,
    cookies: Vec<Stored>,
    policy: Policy,
    seq: u64,
    /// Sites "manter conectado" (sessoes gravadas no disco).
    remembered: Vec<String>,
}

impl CookieJar {
    /// Pote com a chave no heap comum (testes e Pulsar sem paginas protegidas).
    pub fn new(master: &MasterKey, entropy: &'static dyn Entropy, policy: Policy) -> Self {
        Self::with_vault(Vault::derive(master, "cookies"), entropy, policy)
    }

    /// Pote com a chave em memoria protegida da plataforma (paginas
    /// travadas, sem acesso fora do uso).
    pub fn new_protected(master: &MasterKey, platform: &Platform, policy: Policy) -> Self {
        Self::with_vault(Vault::derive_in(master, "cookies", platform.secrets), platform.entropy, policy)
    }

    pub fn with_vault(vault: Vault, entropy: &'static dyn Entropy, policy: Policy) -> Self {
        Self { vault, entropy, cookies: Vec::new(), policy, seq: 0, remembered: Vec::new() }
    }

    /// Marca/desmarca um site como "manter conectado".
    pub fn remember_site(&mut self, site: &str, on: bool) {
        let site = String::from(vela_url::site_of(site));
        self.remembered.retain(|s| *s != site);
        if on {
            self.remembered.push(site);
        }
    }

    pub fn remembered_sites(&self) -> &[String] {
        &self.remembered
    }

    /// Este cookie pode ir para o disco?
    fn persistable(&self, c: &Stored, now: i64) -> bool {
        if !matches!(c.expires, Some(t) if t > now) {
            return false; // cookie de sessao do navegador: nunca
        }
        if !c.sensitive() {
            return true;
        }
        match self.policy.persist_sessions {
            SessionPersistence::Never => false,
            SessionPersistence::Always => true,
            SessionPersistence::RememberedSites => {
                let site = vela_url::site_of(&c.domain);
                self.remembered.iter().any(|s| s == site)
            }
        }
    }

    pub fn policy(&self) -> &Policy {
        &self.policy
    }
    pub fn set_policy(&mut self, p: Policy) {
        self.policy = p;
    }
    pub fn len(&self) -> usize {
        self.cookies.len()
    }
    pub fn is_empty(&self) -> bool {
        self.cookies.is_empty()
    }

    /// Aplica um `Set-Cookie` (ou uma atribuicao a `document.cookie`).
    pub fn set(&mut self, req: &Request<'_>, header: &str, now: i64) -> Result<(), Rejected> {
        let c = parse_set_cookie(header).ok_or(Rejected::Malformed)?;
        let url = req.url;
        let secure_ctx = is_secure_context(url);

        if c.http_only && req.is_script() {
            return Err(Rejected::HttpOnlyFromScript);
        }

        // validade: Max-Age vence Expires; tudo limitado a 400 dias
        let cap = now.saturating_add(self.policy.max_age_cap);
        let expires = match (c.max_age, c.expires) {
            (Some(ma), _) if ma <= 0 => Some(i64::MIN),
            (Some(ma), _) => Some(now.saturating_add(ma).min(cap)),
            (None, Some(t)) => Some(t.min(cap)),
            (None, None) => None,
        };

        // dominio
        let host = url.host.as_str();
        let (domain, host_only) = match c.domain.as_deref() {
            Some(d) if is_ip(host) => {
                if d != host {
                    return Err(Rejected::ForeignDomain);
                }
                (String::from(host), true)
            }
            Some(d) if is_public_suffix(d) => {
                if d != host {
                    return Err(Rejected::PublicSuffix);
                }
                (String::from(host), true)
            }
            Some(d) => {
                if !domain_match(host, d) {
                    return Err(Rejected::ForeignDomain);
                }
                (String::from(d), false)
            }
            None => (String::from(host), true),
        };

        let path = c.path.clone().unwrap_or_else(|| default_path(&url.path));

        if c.secure && !secure_ctx {
            return Err(Rejected::SecureOnInsecureOrigin);
        }
        let same_site = c.same_site.unwrap_or(SameSite::Lax);
        if same_site == SameSite::None && !c.secure {
            return Err(Rejected::SameSiteNoneWithoutSecure);
        }

        // terceiros
        let mut partition = None;
        if !req.same_site() {
            if same_site != SameSite::None {
                return Err(Rejected::CrossSiteSameSite);
            }
            match self.policy.third_party {
                ThirdParty::Block => return Err(Rejected::ThirdPartyBlocked),
                ThirdParty::Partition => partition = Some(String::from(req.top_site)),
                ThirdParty::Allow => {}
            }
        }

        // prefixos (RFC 6265bis §4.1.3, sem diferenciar maiusculas)
        let lname = c.name.to_ascii_lowercase();
        if lname.starts_with("__secure-") && !(c.secure && secure_ctx) {
            return Err(Rejected::PrefixViolation);
        }
        if lname.starts_with("__host-") && !(c.secure && secure_ctx && host_only && path == "/") {
            return Err(Rejected::PrefixViolation);
        }

        // origem insegura nao sobrescreve nem sombreia cookie Secure
        if !secure_ctx {
            let shadows = self.cookies.iter().any(|o| {
                o.secure
                    && o.name == c.name
                    && o.partition == partition
                    && (domain_match(&domain, &o.domain) || domain_match(&o.domain, &domain))
                    && path_match(&path, &o.path)
            });
            if shadows {
                return Err(Rejected::WouldShadowSecure);
            }
        }

        let mut new = Stored {
            name: c.name,
            sealed: Vec::new(),
            domain,
            host_only,
            path,
            expires,
            secure: c.secure,
            http_only: c.http_only,
            same_site,
            partition,
            created: now,
            seq: self.seq,
            last_access: now,
        };
        self.seq += 1;

        if let Some(i) = self.cookies.iter().position(|o| o.same_key(&new)) {
            if self.cookies[i].http_only && req.is_script() {
                return Err(Rejected::OverwriteHttpOnly);
            }
            new.created = self.cookies[i].created;
            new.seq = self.cookies[i].seq;
            self.cookies.swap_remove(i);
        }
        if new.expired(now) {
            return Ok(()); // era um pedido de remocao
        }
        let value = Zeroizing::new(c.value);
        new.sealed = self.vault.seal(self.entropy, &new.aad(), value.as_bytes()).map_err(|_| Rejected::Crypto)?;
        self.cookies.push(new);
        self.enforce_limits(now);
        Ok(())
    }

    /// Valor do cabecalho `Cookie:` (ou de `document.cookie`) para o pedido.
    /// O texto em claro so existe dentro do `Zeroizing` devolvido.
    pub fn get(&mut self, req: &Request<'_>, now: i64) -> Zeroizing<String> {
        let mut out = Zeroizing::new(String::new());
        let same_site = req.same_site();
        let want_partition: Option<&str> = if same_site {
            None
        } else {
            match self.policy.third_party {
                ThirdParty::Block => return out,
                ThirdParty::Partition => Some(req.top_site),
                ThirdParty::Allow => None,
            }
        };
        let url = req.url;
        let secure_ctx = is_secure_context(url);
        let mut picked: Vec<usize> = Vec::new();
        for (i, c) in self.cookies.iter().enumerate() {
            if c.expired(now) || c.partition.as_deref() != want_partition {
                continue;
            }
            let host_ok = if c.host_only { url.host == c.domain } else { domain_match(&url.host, &c.domain) };
            if !host_ok || !path_match(&url.path, &c.path) || (c.secure && !secure_ctx) {
                continue;
            }
            if c.http_only && req.is_script() {
                continue;
            }
            if !same_site {
                // de outro site: None sempre; Lax so em navegacao de topo com GET
                let allowed = matches!(
                    (c.same_site, req.access),
                    (SameSite::None, _) | (SameSite::Lax, Access::Http { top_level_nav: true, safe_method: true })
                );
                if !allowed {
                    continue;
                }
            }
            picked.push(i);
        }
        picked.sort_by(|&a, &b| {
            let (a, b) = (&self.cookies[a], &self.cookies[b]);
            b.path.len().cmp(&a.path.len()).then(a.created.cmp(&b.created)).then(a.seq.cmp(&b.seq))
        });
        let mut bad = Vec::new();
        for i in picked {
            let c = &self.cookies[i];
            let Ok(value) = self.vault.open(&c.aad(), &c.sealed) else {
                bad.push(i); // adulterado: descarta
                continue;
            };
            let Ok(value) = core::str::from_utf8(&value) else { continue };
            if !out.is_empty() {
                out.push_str("; ");
            }
            if !c.name.is_empty() {
                out.push_str(&c.name);
                out.push('=');
            }
            out.push_str(value);
            self.cookies[i].last_access = now;
        }
        bad.sort_unstable_by(|a, b| b.cmp(a));
        for i in bad {
            self.cookies.swap_remove(i);
        }
        out
    }

    /// Remove os cookies expirados.
    pub fn purge(&mut self, now: i64) {
        self.cookies.retain(|c| !c.expired(now));
    }

    /// Esquece um site inteiro: cookies dele e os de terceiros gravados nele.
    pub fn clear_site(&mut self, site: &str) {
        self.cookies.retain(|c| vela_url::site_of(&c.domain) != site && c.partition.as_deref() != Some(site));
    }

    /// Apaga os cookies de sessao (fim da sessao do navegador).
    pub fn end_session(&mut self) {
        self.cookies.retain(|c| c.expires.is_some());
    }

    pub fn clear(&mut self) {
        self.cookies.clear();
    }

    /// Lista para a interface (gerenciador de cookies), sem os valores.
    pub fn list(&self) -> Vec<CookieInfo> {
        self.cookies
            .iter()
            .map(|c| CookieInfo {
                name: c.name.clone(),
                domain: c.domain.clone(),
                path: c.path.clone(),
                expires: c.expires,
                secure: c.secure,
                http_only: c.http_only,
                same_site: c.same_site,
                partition: c.partition.clone(),
                sensitive: c.sensitive(),
            })
            .collect()
    }

    fn enforce_limits(&mut self, now: i64) {
        self.purge(now);
        let last = match self.cookies.last() {
            Some(c) => c,
            None => return,
        };
        let site = String::from(vela_url::site_of(&last.domain));
        let part = last.partition.clone();
        let in_site = |c: &Stored| vela_url::site_of(&c.domain) == site && c.partition == part;
        while self.cookies.iter().filter(|c| in_site(c)).count() > self.policy.max_per_site {
            self.evict_lru(|c| in_site(c));
        }
        while self.cookies.len() > self.policy.max_total {
            self.evict_lru(|_| true);
        }
    }

    fn evict_lru(&mut self, pred: impl Fn(&Stored) -> bool) {
        let victim = self.cookies.iter().enumerate().filter(|(_, c)| pred(c)).min_by_key(|(_, c)| (c.last_access, c.seq)).map(|(i, _)| i);
        if let Some(i) = victim {
            self.cookies.swap_remove(i);
        }
    }
}

/// default-path da RFC 6265 §5.1.4.
fn default_path(uri_path: &str) -> String {
    if !uri_path.starts_with('/') {
        return String::from("/");
    }
    match uri_path.rfind('/') {
        Some(0) | None => String::from("/"),
        Some(i) => String::from(&uri_path[..i]),
    }
}

/// path-match da RFC 6265 §5.1.4: `/foo` casa `/foo`, `/foo/` e `/foo/bar`,
/// mas nao `/foobar`.
pub fn path_match(req_path: &str, cookie_path: &str) -> bool {
    if req_path == cookie_path {
        return true;
    }
    req_path.starts_with(cookie_path) && (cookie_path.ends_with('/') || req_path.as_bytes().get(cookie_path.len()) == Some(&b'/'))
}

#[cfg(test)]
mod tests;
