//! Analise do cabecalho `Set-Cookie` (RFC 6265bis §5.6).

use crate::date::parse_cookie_date;
use alloc::string::String;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SameSite {
    /// Nunca enviado em pedidos de outro site.
    Strict,
    /// Enviado de outro site so em navegacao de topo com metodo seguro (GET).
    /// E o padrao quando o site nao diz nada.
    Lax,
    /// Sempre enviado (exige `Secure`).
    None,
}

/// Cookie como veio do servidor, antes das regras do pote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetCookie {
    pub name: String,
    pub value: String,
    pub domain: Option<String>,
    pub path: Option<String>,
    /// `Max-Age`, em segundos (ja tem prioridade sobre `Expires`).
    pub max_age: Option<i64>,
    pub expires: Option<i64>,
    pub secure: bool,
    pub http_only: bool,
    /// `None` = atributo ausente ou invalido (vira `Lax`).
    pub same_site: Option<SameSite>,
    pub partitioned: bool,
}

/// Limite da RFC 6265bis: nome + valor ate 4096 bytes; cada atributo ate 1024.
pub const MAX_NAME_VALUE: usize = 4096;
pub const MAX_ATTR: usize = 1024;

fn trim_wsp(s: &str) -> &str {
    s.trim_matches(|c| c == ' ' || c == '\t')
}

fn has_ctl(s: &str) -> bool {
    s.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7f)
}

pub fn parse_set_cookie(header: &str) -> Option<SetCookie> {
    if has_ctl(header) {
        return None;
    }
    let (pair, attrs) = match header.find(';') {
        Some(i) => (&header[..i], &header[i + 1..]),
        None => (header, ""),
    };
    let (name, value) = match pair.find('=') {
        Some(i) => (trim_wsp(&pair[..i]), trim_wsp(&pair[i + 1..])),
        None => ("", trim_wsp(pair)),
    };
    if (name.is_empty() && value.is_empty()) || name.len() + value.len() > MAX_NAME_VALUE {
        return None;
    }
    let mut c = SetCookie {
        name: String::from(name),
        value: String::from(value),
        domain: None,
        path: None,
        max_age: None,
        expires: None,
        secure: false,
        http_only: false,
        same_site: None,
        partitioned: false,
    };
    for av in attrs.split(';') {
        let (k, v) = match av.find('=') {
            Some(i) => (trim_wsp(&av[..i]), trim_wsp(&av[i + 1..])),
            None => (trim_wsp(av), ""),
        };
        if v.len() > MAX_ATTR {
            continue;
        }
        match k.to_ascii_lowercase().as_str() {
            "expires" => {
                if let Some(t) = parse_cookie_date(v) {
                    c.expires = Some(t);
                }
            }
            "max-age" => {
                let digits = v.strip_prefix('-').unwrap_or(v);
                if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                    // numeros enormes saturam (o pote limita a 400 dias de qualquer jeito)
                    let n = v.parse::<i64>().unwrap_or(if v.starts_with('-') { i64::MIN } else { i64::MAX });
                    c.max_age = Some(n);
                }
            }
            "domain" => {
                let d = v.strip_prefix('.').unwrap_or(v);
                c.domain = if d.is_empty() { None } else { Some(d.to_ascii_lowercase()) };
            }
            "path" => {
                c.path = if v.starts_with('/') { Some(String::from(v)) } else { None };
            }
            "secure" => c.secure = true,
            "httponly" => c.http_only = true,
            "samesite" => {
                c.same_site = match v.to_ascii_lowercase().as_str() {
                    "strict" => Some(SameSite::Strict),
                    "lax" => Some(SameSite::Lax),
                    "none" => Some(SameSite::None),
                    _ => None,
                }
            }
            "partitioned" => c.partitioned = true,
            _ => {}
        }
    }
    Some(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_header() {
        let c = parse_set_cookie("SID=abc 123; Domain=.Example.com; Path=/app; Secure; HttpOnly; SameSite=Strict; Max-Age=60; Expires=Wed, 21 Oct 2015 07:28:00 GMT").unwrap();
        assert_eq!(c.name, "SID");
        assert_eq!(c.value, "abc 123");
        assert_eq!(c.domain.as_deref(), Some("example.com"));
        assert_eq!(c.path.as_deref(), Some("/app"));
        assert!(c.secure && c.http_only);
        assert_eq!(c.same_site, Some(SameSite::Strict));
        assert_eq!(c.max_age, Some(60));
        assert_eq!(c.expires, Some(1445412480));
    }

    #[test]
    fn odd_inputs() {
        assert!(parse_set_cookie("").is_none());
        assert!(parse_set_cookie("=").is_none());
        assert!(parse_set_cookie("a=b\x01c").is_none());
        let c = parse_set_cookie("solto").unwrap();
        assert_eq!((c.name.as_str(), c.value.as_str()), ("", "solto"));
        let c = parse_set_cookie("a=1; Path=relativo; Max-Age=abc; SameSite=talvez").unwrap();
        assert_eq!(c.path, None);
        assert_eq!(c.max_age, None);
        assert_eq!(c.same_site, None);
        assert_eq!(parse_set_cookie("a=1; Max-Age=-5").unwrap().max_age, Some(-5));
    }
}
