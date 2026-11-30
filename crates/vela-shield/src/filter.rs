//! Analise e casamento de regras de rede no formato Adblock Plus / uBlock.

use crate::{Request, ResourceType};
use alloc::string::String;
use alloc::vec::Vec;
use hashbrown::HashMap;

pub(crate) enum Line {
    Rule(Rule),
    Cosmetic,
    Unsupported,
    Skip,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Lit(Vec<u8>),
    Star,
    Sep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Anchor {
    None,
    /// `|` no inicio: comeco da URL
    Start,
    /// `||`: comeco de um rotulo do host
    Host,
}

/// Tipos aos quais uma regra sem opcao de tipo se aplica: todos menos o
/// documento de topo (como no Adblock Plus; bloquear a pagina pedida pelo
/// usuario exige `$document`).
const ALL_TYPES: u16 = 0x7ff;
const DEFAULT_TYPES: u16 = ALL_TYPES & !(1 << ResourceType::Document as u8);

#[derive(Debug, Clone)]
pub(crate) struct Rule {
    pub text: String,
    pub exception: bool,
    pub important: bool,
    parts: Vec<Part>,
    anchor: Anchor,
    anchor_end: bool,
    types: u16,
    third_party: Option<bool>,
    domains_inc: Vec<String>,
    domains_exc: Vec<String>,
    match_case: bool,
}

pub(crate) struct Ctx<'a> {
    pub url: &'a str,
    pub url_lc: &'a str,
    pub req: &'a Request<'a>,
}

fn is_cosmetic(l: &str) -> bool {
    ["##", "#@#", "#?#", "#$#", "#%#", "#@$#", "#@?#", "#@%#"].iter().any(|m| l.contains(m))
}

pub(crate) fn parse_line(raw: &str) -> Line {
    let l = raw.trim();
    if l.is_empty() || l.starts_with('!') || l.starts_with('[') {
        return Line::Skip;
    }
    if is_cosmetic(l) {
        return Line::Cosmetic;
    }
    if l.starts_with('#') {
        return Line::Skip;
    }
    if let Some(h) = hosts_line(l) {
        return match h {
            Some(host) => {
                let mut text = String::from("||");
                text.push_str(host);
                text.push('^');
                match parse_rule(&text) {
                    Some(r) => Line::Rule(r),
                    None => Line::Unsupported,
                }
            }
            None => Line::Skip,
        };
    }
    match parse_rule(l) {
        Some(r) => Line::Rule(r),
        None => Line::Unsupported,
    }
}

/// Linha de arquivo hosts? `Some(Some(host))` regra, `Some(None)` ignorar.
fn hosts_line(l: &str) -> Option<Option<&str>> {
    let mut it = l.split_whitespace();
    let ip = it.next()?;
    if !matches!(ip, "0.0.0.0" | "127.0.0.1" | "::" | "::1") {
        return None;
    }
    let Some(host) = it.next() else { return Some(None) };
    let host = host.split('#').next().unwrap_or("");
    let skip = host.is_empty()
        || matches!(host, "localhost" | "localhost.localdomain" | "local" | "broadcasthost" | "0.0.0.0")
        || host.starts_with("ip6-")
        || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_');
    Some(if skip { None } else { Some(host) })
}

fn parse_rule(text: &str) -> Option<Rule> {
    let mut r = Rule {
        text: String::from(text),
        exception: false,
        important: false,
        parts: Vec::new(),
        anchor: Anchor::None,
        anchor_end: false,
        types: DEFAULT_TYPES,
        third_party: None,
        domains_inc: Vec::new(),
        domains_exc: Vec::new(),
        match_case: false,
    };
    let mut s = text;
    if let Some(rest) = s.strip_prefix("@@") {
        r.exception = true;
        s = rest;
    }
    let (pat, opts) = match s.rfind('$') {
        Some(i) if i + 1 < s.len() && !s[i + 1..].contains('/') => (&s[..i], Some(&s[i + 1..])),
        _ => (s, None),
    };
    if let Some(o) = opts {
        parse_options(&mut r, o)?;
    }
    if pat.len() > 1 && pat.starts_with('/') && pat.ends_with('/') {
        return None; // expressao regular: ainda nao suportada
    }
    let mut p = pat;
    if let Some(x) = p.strip_prefix("||") {
        r.anchor = Anchor::Host;
        p = x;
    } else if let Some(x) = p.strip_prefix('|') {
        r.anchor = Anchor::Start;
        p = x;
    }
    if let Some(x) = p.strip_suffix('|') {
        r.anchor_end = true;
        p = x;
    }
    let mut lit = Vec::new();
    for &b in p.as_bytes() {
        match b {
            b'*' | b'^' => {
                if !lit.is_empty() {
                    r.parts.push(Part::Lit(core::mem::take(&mut lit)));
                }
                let part = if b == b'*' { Part::Star } else { Part::Sep };
                if !(part == Part::Star && r.parts.last() == Some(&Part::Star)) {
                    r.parts.push(part);
                }
            }
            _ => lit.push(if r.match_case { b } else { b.to_ascii_lowercase() }),
        }
    }
    if !lit.is_empty() {
        r.parts.push(Part::Lit(lit));
    }
    // '*' nas pontas nao muda nada
    if r.anchor == Anchor::None && r.parts.first() == Some(&Part::Star) {
        r.parts.remove(0);
    }
    if r.parts.last() == Some(&Part::Star) {
        r.parts.pop();
        r.anchor_end = false;
    }
    if r.parts.is_empty() && r.domains_inc.is_empty() && r.third_party.is_none() && r.types == DEFAULT_TYPES {
        return None; // bloquearia tudo
    }
    Some(r)
}

fn type_bit(name: &str) -> Option<u16> {
    let t = match name {
        "script" => ResourceType::Script,
        "image" => ResourceType::Image,
        "stylesheet" | "css" => ResourceType::Stylesheet,
        "font" => ResourceType::Font,
        "media" => ResourceType::Media,
        "xmlhttprequest" | "xhr" => ResourceType::Xhr,
        "subdocument" | "frame" => ResourceType::Subdocument,
        "websocket" => ResourceType::WebSocket,
        "ping" | "beacon" => ResourceType::Ping,
        "other" | "object" => ResourceType::Other,
        "document" | "doc" => ResourceType::Document,
        "all" => return Some(ALL_TYPES),
        _ => return None,
    };
    Some(t.bit())
}

fn parse_options(r: &mut Rule, opts: &str) -> Option<()> {
    let (mut pos, mut neg) = (0u16, 0u16);
    for raw in opts.split(',') {
        let o = raw.trim();
        let (negated, name) = match o.strip_prefix('~') {
            Some(n) => (true, n),
            None => (false, o),
        };
        let lname = name.to_ascii_lowercase();
        if let Some(v) = lname.strip_prefix("domain=").or_else(|| lname.strip_prefix("from=")) {
            for d in v.split('|').filter(|d| !d.is_empty()) {
                match d.strip_prefix('~') {
                    Some(x) => r.domains_exc.push(String::from(x)),
                    None => r.domains_inc.push(String::from(d)),
                }
            }
            continue;
        }
        match lname.as_str() {
            "third-party" | "3p" => r.third_party = Some(!negated),
            "first-party" | "1p" => r.third_party = Some(negated),
            "important" => r.important = true,
            "match-case" => r.match_case = true,
            _ => {
                let bit = type_bit(&lname)?; // opcao desconhecida: descarta a regra
                if negated {
                    neg |= bit;
                } else {
                    pos |= bit;
                }
            }
        }
    }
    r.types = if pos != 0 { pos } else { DEFAULT_TYPES };
    r.types &= !neg;
    if r.types == 0 {
        return None;
    }
    Some(())
}

fn is_sep(b: u8) -> bool {
    !(b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'%') || b >= 0x80)
}

fn glob(parts: &[Part], s: &[u8], i: usize, end: bool) -> bool {
    let Some((first, rest)) = parts.split_first() else {
        return !end || i == s.len();
    };
    match first {
        Part::Lit(l) => s[i..].starts_with(l) && glob(rest, s, i + l.len(), end),
        Part::Sep => {
            if i == s.len() {
                glob(rest, s, i, end)
            } else {
                is_sep(s[i]) && glob(rest, s, i + 1, end)
            }
        }
        Part::Star => {
            if let Some(Part::Lit(l)) = rest.first() {
                let mut j = i;
                while let Some(k) = find(&s[j..], l) {
                    if glob(rest, s, j + k, end) {
                        return true;
                    }
                    j += k + 1;
                }
                false
            } else {
                (i..=s.len()).any(|j| glob(rest, s, j, end))
            }
        }
    }
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    if n.is_empty() {
        return Some(0);
    }
    if n.len() > h.len() {
        return None;
    }
    let f = n[0];
    let mut i = 0;
    while i + n.len() <= h.len() {
        {
            let k = h[i..h.len() - n.len() + 1].iter().position(|&b| b == f)?;
            i += k;
            if &h[i..i + n.len()] == n {
                return Some(i);
            }
            i += 1;
        }
    }
    None
}

/// Inicio e fim do host dentro da URL.
fn host_range(s: &[u8]) -> (usize, usize) {
    let start = find(s, b"://").map(|i| i + 3).unwrap_or(0);
    let mut end = start + s[start..].iter().position(|&b| matches!(b, b'/' | b'?' | b'#')).unwrap_or(s.len() - start);
    let mut hs = start;
    if let Some(at) = s[start..end].iter().rposition(|&b| b == b'@') {
        hs = start + at + 1;
    }
    if s.get(hs) != Some(&b'[') {
        if let Some(c) = s[hs..end].iter().position(|&b| b == b':') {
            end = hs + c;
        }
    }
    (hs, end)
}

impl Rule {
    fn pattern_matches(&self, s: &[u8]) -> bool {
        match self.anchor {
            Anchor::Start => glob(&self.parts, s, 0, self.anchor_end),
            Anchor::Host => {
                let (hs, he) = host_range(s);
                (hs..he).filter(|&i| i == hs || s[i - 1] == b'.').any(|i| glob(&self.parts, s, i, self.anchor_end))
            }
            Anchor::None => match self.parts.first() {
                Some(Part::Lit(l)) => {
                    let mut j = 0;
                    while let Some(k) = find(&s[j..], l) {
                        if glob(&self.parts, s, j + k, self.anchor_end) {
                            return true;
                        }
                        j += k + 1;
                    }
                    false
                }
                _ => (0..=s.len()).any(|i| glob(&self.parts, s, i, self.anchor_end)),
            },
        }
    }

    pub fn matches(&self, c: &Ctx<'_>) -> bool {
        let req = c.req;
        if !self.domains_inc.is_empty() && !self.domains_inc.iter().any(|d| vela_url::domain_match(req.top_host, d)) {
            return false;
        }
        if self.domains_exc.iter().any(|d| vela_url::domain_match(req.top_host, d)) {
            return false;
        }
        if self.types & req.rtype.bit() == 0 {
            return false;
        }
        if let Some(tp) = self.third_party {
            if tp != req.third_party() {
                return false;
            }
        }
        let s = if self.match_case { c.url } else { c.url_lc };
        self.pattern_matches(s.as_bytes())
    }

    /// Excecao `@@...$document`: libera todos os recursos da pagina.
    pub fn whitelists_page(&self) -> bool {
        self.exception && self.types & ResourceType::Document.bit() != 0
    }

    /// A pagina de topo casa com esta regra (para `whitelists_page`)?
    pub fn matches_page(&self, top_host: &str) -> bool {
        if !self.domains_inc.is_empty() && !self.domains_inc.iter().any(|d| vela_url::domain_match(top_host, d)) {
            return false;
        }
        let mut top = String::from("https://");
        top.push_str(top_host);
        top.push('/');
        self.pattern_matches(top.as_bytes())
    }

    /// `||host^` puro: indexado por host.
    pub fn pure_host(&self) -> Option<&str> {
        if self.anchor != Anchor::Host || self.match_case {
            return None;
        }
        match self.parts.as_slice() {
            [Part::Lit(h), Part::Sep] => {
                let ok = !h.is_empty()
                    && h[0] != b'.'
                    && h[h.len() - 1] != b'.'
                    && h.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_');
                if ok {
                    core::str::from_utf8(h).ok()
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Token que toda URL casada contem como "palavra" inteira; o mais raro
    /// no indice atual. `None` = regra generica.
    pub fn best_token(&self, index: &HashMap<u64, Vec<u32>>) -> Option<u64> {
        if self.match_case {
            return None;
        }
        let mut best: Option<(usize, usize, u64)> = None; // (uso no indice, -len, hash)
        for (k, part) in self.parts.iter().enumerate() {
            let Part::Lit(l) = part else { continue };
            let left_bounded = |a: usize| {
                a > 0
                    || match k.checked_sub(1).map(|p| &self.parts[p]) {
                        None => self.anchor != Anchor::None,
                        Some(Part::Sep) => true,
                        _ => false,
                    }
            };
            let right_bounded = |b: usize| {
                b < l.len()
                    || match self.parts.get(k + 1) {
                        None => self.anchor_end,
                        Some(Part::Sep) => true,
                        _ => false,
                    }
            };
            let mut a = 0;
            while a < l.len() {
                if !l[a].is_ascii_alphanumeric() {
                    a += 1;
                    continue;
                }
                let mut b = a;
                while b < l.len() && l[b].is_ascii_alphanumeric() {
                    b += 1;
                }
                let tok = &l[a..b];
                if tok.len() >= 2 && left_bounded(a) && right_bounded(b) && !BAD_TOKENS.contains(&tok) {
                    let h = fnv(tok);
                    let used = index.get(&h).map_or(0, |v| v.len());
                    let key = (used, usize::MAX - tok.len(), h);
                    if best.is_none_or(|b| key < b) {
                        best = Some(key);
                    }
                }
                a = b;
            }
        }
        best.map(|b| b.2)
    }
}

/// Tokens presentes em quase toda URL: inuteis como chave de indice.
const BAD_TOKENS: &[&[u8]] = &[b"http", b"https", b"www", b"com", b"net", b"org", b"js", b"html", b"php", b"wss"];

pub(crate) fn fnv(b: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &x in b {
        h ^= x as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Hashes de todas as "palavras" alfanumericas da URL.
pub(crate) fn url_tokens(url_lc: &str) -> impl Iterator<Item = u64> + '_ {
    url_lc.as_bytes().split(|b| !b.is_ascii_alphanumeric()).filter(|t| t.len() >= 2).map(fnv)
}
