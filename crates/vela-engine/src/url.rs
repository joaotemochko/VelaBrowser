//! URLs http(s): analise, resolucao de relativas (RFC 3986 5.2) e o que o
//! usuario digita na barra de endereco. Portado de url.c.

use crate::util::{istarts, url_encode_component};

pub const URLMAX: usize = 8192;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Url {
    pub https: bool,
    pub host: String,
    pub port: u16,
    /// caminho + query, sem o fragmento
    pub path: String,
    pub frag: String,
}

fn is_ip_literal(h: &str) -> bool {
    let mut dots = 0;
    for c in h.bytes() {
        if c == b'.' {
            dots += 1
        } else if !c.is_ascii_digit() {
            return false;
        }
    }
    dots == 3
}

impl Url {
    /// So URLs http(s) absolutas.
    pub fn parse(s: &str) -> Option<Url> {
        let s = s.trim_start_matches(' ');
        let (https, rest) = if istarts(s, "https://") {
            (true, &s[8..])
        } else if istarts(s, "http://") {
            (false, &s[7..])
        } else {
            return None;
        };
        let b = rest.as_bytes();
        let mut e = 0;
        while e < b.len() && !matches!(b[e], b'/' | b'?' | b'#') {
            e += 1;
        }
        let mut auth = &rest[..e];
        if let Some(at) = auth.rfind('@') {
            auth = &auth[at + 1..];
        }
        let (h, port_s) = match auth.find(':') {
            Some(c) => (&auth[..c], Some(&auth[c + 1..])),
            None => (auth, None),
        };
        let host: String = h.chars().take(255).collect::<String>().to_ascii_lowercase();
        if host.is_empty() {
            return None;
        }
        let mut port = if https { 443 } else { 80 };
        if let Some(ps) = port_s {
            if !ps.is_empty() {
                let mut p: u32 = 0;
                for c in ps.bytes() {
                    if !c.is_ascii_digit() {
                        break;
                    }
                    p = p * 10 + (c - b'0') as u32;
                    if p > 65535 {
                        return None;
                    }
                }
                if p == 0 {
                    return None;
                }
                port = p as u16;
            }
        }
        let tail = &rest[e..];
        let (pq, frag) = match tail.find('#') {
            Some(h) => (&tail[..h], &tail[h + 1..]),
            None => (tail, ""),
        };
        let mut path = String::with_capacity(pq.len() + 1);
        if !pq.starts_with('/') {
            path.push('/');
        }
        for c in pq.chars() {
            if path.len() >= URLMAX - 4 {
                break;
            }
            match c {
                ' ' => path.push_str("%20"),
                '\n' | '\r' | '\t' => {}
                _ => path.push(c),
            }
        }
        let frag: String = crate::util::prefix_bytes(frag, 255).to_string();
        Some(Url { https, host, port, path, frag })
    }

    /// Sem o fragmento.
    pub fn format(&self) -> String {
        let def = if self.https { 443 } else { 80 };
        let sch = if self.https { "https" } else { "http" };
        if self.port != def {
            format!("{}://{}:{}{}", sch, self.host, self.port, self.path)
        } else {
            format!("{}://{}{}", sch, self.host, self.path)
        }
    }
    pub fn format_full(&self) -> String {
        let mut s = self.format();
        if !self.frag.is_empty() {
            s.push('#');
            s.push_str(&self.frag);
        }
        s
    }
}

/// Remove "." e ".." de um caminho (sem a query).
fn remove_dots(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut inp = path.to_string();
    let mut pos = 0;
    loop {
        let rest = &inp[pos..];
        if rest.is_empty() {
            break;
        }
        if rest.starts_with("../") {
            pos += 3;
        } else if rest.starts_with("./") || rest.starts_with("/./") {
            pos += 2;
        } else if rest == "/." {
            inp = "/".to_string();
            pos = 0;
        } else if rest.starts_with("/../") || rest == "/.." {
            if rest == "/.." {
                inp = "/".to_string();
                pos = 0;
            } else {
                pos += 3;
            }
            while let Some(c) = out.pop() {
                if c == '/' {
                    break;
                }
            }
        } else if rest == "." || rest == ".." {
            break;
        } else {
            let rb = rest.as_bytes();
            let mut k = 0;
            if rb[0] == b'/' {
                k = 1;
            }
            while k < rb.len() && rb[k] != b'/' {
                k += 1;
            }
            out.push_str(&rest[..k]);
            pos += k;
        }
    }
    out
}

/// Resolve `r` contra `base`. Outros esquemas (mailto:, data:...) passam como estao.
pub fn resolve(base: &str, r: &str) -> Option<String> {
    let r = r.trim_start_matches([' ', '\n', '\t']);
    let r = r.trim_end_matches([' ', '\n', '\t', '\r']);
    if istarts(r, "http://") || istarts(r, "https://") {
        return Url::parse(r).map(|u| u.format_full());
    }
    for c in r.bytes() {
        if c == b'/' || c == b'?' || c == b'#' {
            break;
        }
        if c == b':' {
            return Some(r.to_string());
        }
    }
    let b = Url::parse(base)?;
    if let Some(rest) = r.strip_prefix("//") {
        let tmp = format!("{}://{}", if b.https { "https" } else { "http" }, rest);
        return resolve(base, &tmp);
    }
    let mut u = b.clone();
    u.frag.clear();
    let (rref, hash) = match r.find('#') {
        Some(h) => (&r[..h], Some(&r[h + 1..])),
        None => (r, None),
    };
    if let Some(h) = hash {
        u.frag = crate::util::prefix_bytes(h, 255).to_string();
    }
    if rref.is_empty() {
        // so fragmento: mesmo documento
    } else if rref.starts_with('?') {
        if let Some(q) = u.path.find('?') {
            u.path.truncate(q);
        }
        u.path.push_str(rref);
    } else {
        let merged = if rref.starts_with('/') {
            rref.to_string()
        } else {
            let mut p = u.path.clone();
            if let Some(q) = p.find('?') {
                p.truncate(q);
            }
            let dl = p.rfind('/').map(|s| s + 1).unwrap_or(0);
            format!("{}{}", &p[..dl], rref)
        };
        let (pp, query) = match merged.find('?') {
            Some(q) => (&merged[..q], &merged[q..]),
            None => (merged.as_str(), ""),
        };
        let mut np = remove_dots(pp);
        if np.is_empty() {
            np.push('/');
        }
        np.push_str(query);
        u.path = np;
    }
    Some(u.format_full())
}

/// O que foi digitado na barra -> URL absoluta. Sem esquema: IPs e portas
/// explicitas usam http (servidores locais); o resto, https. Uma palavra
/// solta vira pesquisa.
pub fn from_input(t: &str) -> String {
    let t = t.trim_start_matches(' ').trim_end();
    if istarts(t, "http://") || istarts(t, "https://") || istarts(t, "about:") || istarts(t, "vela:") || istarts(t, "data:") {
        return t.to_string();
    }
    let tb = t.as_bytes();
    let mut n = 0;
    while n < tb.len() && !matches!(tb[n], b'/' | b':' | b'?') && n < 255 {
        n += 1;
    }
    let host = &t[..n];
    let has_port = n < tb.len() && tb[n] == b':';
    let local = is_ip_literal(host) || has_port || host == "localhost";
    if (!host.contains('.') && !local) || t.contains(' ') {
        let mut b = String::from("https://lite.duckduckgo.com/lite/?q=");
        url_encode_component(&mut b, t);
        return b;
    }
    format!("{}://{}", if local { "http" } else { "https" }, t)
}

/// Origem "esquema://host[:porta]" de uma URL http(s).
pub fn origin_of(u: &str) -> String {
    match Url::parse(u) {
        Some(p) => {
            let mut x = p.clone();
            x.path.clear();
            x.format()
        }
        None => "null".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rfc3986() {
        let b = "http://a/b/c/d;p?q";
        assert_eq!(resolve(b, "g").unwrap(), "http://a/b/c/g");
        assert_eq!(resolve(b, "./g").unwrap(), "http://a/b/c/g");
        assert_eq!(resolve(b, "g/").unwrap(), "http://a/b/c/g/");
        assert_eq!(resolve(b, "/g").unwrap(), "http://a/g");
        assert_eq!(resolve(b, "//g").unwrap(), "http://g/");
        assert_eq!(resolve(b, "?y").unwrap(), "http://a/b/c/d;p?y");
        assert_eq!(resolve(b, "g?y").unwrap(), "http://a/b/c/g?y");
        assert_eq!(resolve(b, "#s").unwrap(), "http://a/b/c/d;p?q#s");
        assert_eq!(resolve(b, "..").unwrap(), "http://a/b/");
        assert_eq!(resolve(b, "../g").unwrap(), "http://a/b/g");
        assert_eq!(resolve(b, "../..").unwrap(), "http://a/");
        assert_eq!(resolve(b, "../../g").unwrap(), "http://a/g");
        assert_eq!(resolve(b, "mailto:x@y").unwrap(), "mailto:x@y");
    }
    #[test]
    fn typed() {
        assert_eq!(from_input("example.com"), "https://example.com");
        assert_eq!(from_input("localhost:8080/x"), "http://localhost:8080/x");
        assert!(from_input("rust").starts_with("https://lite.duckduckgo.com/lite/?q=rust"));
        let u = Url::parse("HTTPS://User@Example.COM:8443/a b#f").unwrap();
        assert_eq!(u.host, "example.com");
        assert_eq!(u.port, 8443);
        assert_eq!(u.path, "/a%20b");
        assert_eq!(u.frag, "f");
    }
}
