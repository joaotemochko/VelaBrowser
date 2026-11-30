//! URLs do Vela: o minimo que rede, cookies e bloqueador precisam
//! (esquema, host, porta, caminho, query) e a nocao de **site**
//! (dominio registravel, eTLD+1), base do isolamento de cookies e da
//! deteccao de terceiros.
#![no_std]

extern crate alloc;

mod psl;

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

pub use psl::{is_public_suffix, public_suffix_len};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    Http,
    Https,
    Ws,
    Wss,
}

impl Scheme {
    pub fn default_port(self) -> u16 {
        match self {
            Scheme::Http | Scheme::Ws => 80,
            Scheme::Https | Scheme::Wss => 443,
        }
    }
    pub fn is_secure(self) -> bool {
        matches!(self, Scheme::Https | Scheme::Wss)
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Scheme::Http => "http",
            Scheme::Https => "https",
            Scheme::Ws => "ws",
            Scheme::Wss => "wss",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    pub scheme: Scheme,
    /// Minusculo, sem colchetes em IPv6.
    pub host: String,
    pub port: u16,
    /// Sempre comeca com '/'; sem query e sem fragmento.
    pub path: String,
    /// Sem o '?' inicial.
    pub query: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlError {
    NoScheme,
    UnsupportedScheme,
    EmptyHost,
    BadPort,
    BadHost,
}

impl Url {
    /// Analisa uma URL absoluta http(s)/ws(s).
    pub fn parse(s: &str) -> Result<Url, UrlError> {
        let s = s.trim();
        let (scheme_str, rest) = s.split_once("://").ok_or(UrlError::NoScheme)?;
        let scheme = match scheme_str.to_ascii_lowercase().as_str() {
            "http" => Scheme::Http,
            "https" => Scheme::Https,
            "ws" => Scheme::Ws,
            "wss" => Scheme::Wss,
            _ => return Err(UrlError::UnsupportedScheme),
        };
        let rest = rest.split('#').next().unwrap_or("");
        let auth_end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(auth_end);
        // descarta credenciais "user:pass@"
        let hostport = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
        let (host, port) = split_host_port(hostport)?;
        let port = match port {
            Some(p) => p.parse::<u16>().map_err(|_| UrlError::BadPort)?,
            None => scheme.default_port(),
        };
        let host = normalize_host(host)?;
        let (path, query) = match tail.split_once('?') {
            Some((p, q)) => (p, Some(String::from(q))),
            None => (tail, None),
        };
        let path = if path.is_empty() { String::from("/") } else { String::from(path) };
        Ok(Url { scheme, host, port, path, query })
    }

    /// Site (eTLD+1) do host: `www.bbc.co.uk` -> `bbc.co.uk`.
    pub fn site(&self) -> &str {
        site_of(&self.host)
    }

    /// Caminho + query, como vai na linha de pedido HTTP.
    pub fn path_and_query(&self) -> String {
        let mut s = self.path.clone();
        if let Some(q) = &self.query {
            s.push('?');
            s.push_str(q);
        }
        s
    }
}

impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.scheme.as_str())?;
        f.write_str("://")?;
        if self.host.contains(':') {
            write!(f, "[{}]", self.host)?;
        } else {
            f.write_str(&self.host)?;
        }
        if self.port != self.scheme.default_port() {
            write!(f, ":{}", self.port)?;
        }
        f.write_str(&self.path_and_query())
    }
}

fn split_host_port(hp: &str) -> Result<(&str, Option<&str>), UrlError> {
    if let Some(rest) = hp.strip_prefix('[') {
        let end = rest.find(']').ok_or(UrlError::BadHost)?;
        let host = &rest[..end];
        let after = &rest[end + 1..];
        return match after.strip_prefix(':') {
            Some(p) if !p.is_empty() => Ok((host, Some(p))),
            _ if after.is_empty() || after == ":" => Ok((host, None)),
            _ => Err(UrlError::BadHost),
        };
    }
    match hp.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() => Ok((h, Some(p))),
        Some((h, _)) => Ok((h, None)),
        None => Ok((hp, None)),
    }
}

fn normalize_host(h: &str) -> Result<String, UrlError> {
    let h = h.trim_end_matches('.');
    if h.is_empty() {
        return Err(UrlError::EmptyHost);
    }
    let mut out = String::with_capacity(h.len());
    for c in h.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | ':') || !c.is_ascii() {
            out.push(c);
        } else {
            return Err(UrlError::BadHost);
        }
    }
    Ok(out)
}

/// O host e um endereco IP (v4 ou v6)? IPs nao tem dominio registravel.
pub fn is_ip(host: &str) -> bool {
    if host.contains(':') {
        return true;
    }
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.len() <= 3 && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Dominio registravel (eTLD+1). Para IPs, `localhost` e sufixos publicos
/// puros devolve o proprio host.
pub fn site_of(host: &str) -> &str {
    if is_ip(host) {
        return host;
    }
    let ps = public_suffix_len(host);
    if ps >= host.len() {
        return host;
    }
    // host = ... label "." sufixo; pega o label antes do sufixo
    let before = &host[..host.len() - ps - 1];
    match before.rfind('.') {
        Some(i) => &host[i + 1..],
        None => host,
    }
}

/// `host` e igual a `domain` ou subdominio dele (RFC 6265 domain-match).
pub fn domain_match(host: &str, domain: &str) -> bool {
    if host == domain {
        return true;
    }
    !is_ip(host) && host.len() > domain.len() && host.ends_with(domain) && host.as_bytes()[host.len() - domain.len() - 1] == b'.'
}

/// Os dois hosts sao do mesmo site?
pub fn same_site(a: &str, b: &str) -> bool {
    site_of(a) == site_of(b)
}

/// Contexto seguro para cookies `Secure`: https/wss, ou localhost.
pub fn is_secure_context(u: &Url) -> bool {
    u.scheme.is_secure() || u.host == "localhost" || u.host.ends_with(".localhost") || u.host == "127.0.0.1" || u.host == "::1"
}

/// Resolve uma referencia (absoluta, `//host`, `/caminho`, relativa, `?q`,
/// `#frag`) contra a URL base (RFC 3986 §5.2). `None` para esquemas que nao
/// sao http(s)/ws(s) (`data:`, `javascript:`, `mailto:`...).
pub fn resolve(base: &Url, reference: &str) -> Option<Url> {
    let r = reference.trim();
    let r = r.split('#').next().unwrap_or("");
    if let Some(i) = r.find(':') {
        let scheme = &r[..i];
        if !scheme.is_empty() && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b)) && !r[..i].contains('/') {
            return Url::parse(r).ok();
        }
    }
    if let Some(rest) = r.strip_prefix("//") {
        let mut s = String::from(base.scheme.as_str());
        s.push_str("://");
        s.push_str(rest);
        return Url::parse(&s).ok();
    }
    let mut u = base.clone();
    if r.is_empty() {
        return Some(u);
    }
    let (path_part, query) = match r.split_once('?') {
        Some((p, q)) => (p, Some(String::from(q))),
        None => (r, None),
    };
    if path_part.is_empty() {
        u.query = query;
        return Some(u);
    }
    let merged = if path_part.starts_with('/') {
        String::from(path_part)
    } else {
        let dir = match base.path.rfind('/') {
            Some(i) => &base.path[..=i],
            None => "/",
        };
        let mut m = String::from(dir);
        m.push_str(path_part);
        m
    };
    u.path = remove_dot_segments(&merged);
    u.query = query;
    Some(u)
}

fn remove_dot_segments(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let segs: Vec<&str> = path.split('/').collect();
    for (i, seg) in segs.iter().enumerate() {
        let last = i == segs.len() - 1;
        match *seg {
            "." => {
                if last {
                    out.push("");
                }
            }
            ".." => {
                if out.len() > 1 {
                    out.pop();
                }
                if last {
                    out.push("");
                }
            }
            s => out.push(s),
        }
    }
    let mut s = out.join("/");
    if !s.starts_with('/') {
        s.insert(0, '/');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_references() {
        let b = Url::parse("https://a.com/x/y/pagina.html?q=1").unwrap();
        let r = |s: &str| resolve(&b, s).map(|u| u.to_string());
        assert_eq!(r("img.png").as_deref(), Some("https://a.com/x/y/img.png"));
        assert_eq!(r("../css/s.css").as_deref(), Some("https://a.com/x/css/s.css"));
        assert_eq!(r("../../../../z").as_deref(), Some("https://a.com/z"));
        assert_eq!(r("/abs?v=2").as_deref(), Some("https://a.com/abs?v=2"));
        assert_eq!(r("//cdn.b.net/lib.js").as_deref(), Some("https://cdn.b.net/lib.js"));
        assert_eq!(r("?p=3").as_deref(), Some("https://a.com/x/y/pagina.html?p=3"));
        assert_eq!(r("./").as_deref(), Some("https://a.com/x/y/"));
        assert_eq!(r("http://outro.org/").as_deref(), Some("http://outro.org/"));
        assert_eq!(r("data:image/png;base64,AAAA"), None);
        assert_eq!(r("javascript:void(0)"), None);
    }
    use alloc::string::ToString;

    #[test]
    fn parse_basic() {
        let u = Url::parse("HTTPS://User:pw@WWW.Example.COM:8443/a/b?x=1#frag").unwrap();
        assert_eq!(u.scheme, Scheme::Https);
        assert_eq!(u.host, "www.example.com");
        assert_eq!(u.port, 8443);
        assert_eq!(u.path, "/a/b");
        assert_eq!(u.query.as_deref(), Some("x=1"));
        assert_eq!(u.to_string(), "https://www.example.com:8443/a/b?x=1");
        assert_eq!(Url::parse("http://a.com").unwrap().path, "/");
        assert_eq!(Url::parse("http://[::1]:80/").unwrap().host, "::1");
        assert!(Url::parse("ftp://a.com/").is_err());
        assert!(Url::parse("a.com/").is_err());
    }

    #[test]
    fn sites() {
        assert_eq!(site_of("www.bbc.co.uk"), "bbc.co.uk");
        assert_eq!(site_of("a.b.globo.com.br"), "globo.com.br");
        assert_eq!(site_of("news.ycombinator.com"), "ycombinator.com");
        assert_eq!(site_of("user.github.io"), "user.github.io");
        assert_eq!(site_of("com.br"), "com.br");
        assert_eq!(site_of("localhost"), "localhost");
        assert_eq!(site_of("10.0.2.2"), "10.0.2.2");
        assert!(same_site("a.google.com", "google.com"));
        assert!(!same_site("alice.github.io", "bob.github.io"));
    }

    #[test]
    fn domain_matching() {
        assert!(domain_match("www.example.com", "example.com"));
        assert!(!domain_match("badexample.com", "example.com"));
        assert!(!domain_match("1.2.3.4", "2.3.4"));
    }
}
