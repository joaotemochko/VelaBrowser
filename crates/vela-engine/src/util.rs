//! Utilidades de texto usadas por todo o motor (portadas de util.c).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

#[inline]
pub fn lower(c: u8) -> u8 {
    c.to_ascii_lowercase()
}
#[inline]
pub fn is_ws(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')
}

/// Igualdade sem diferenciar maiusculas (ASCII).
#[inline]
pub fn ieq(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}
#[inline]
pub fn ieq_b(a: &[u8], b: &str) -> bool {
    a.eq_ignore_ascii_case(b.as_bytes())
}
/// `s` comeca com `p` (sem diferenciar maiusculas)?
#[inline]
pub fn istarts(s: &str, p: &str) -> bool {
    s.len() >= p.len() && s.as_bytes()[..p.len()].eq_ignore_ascii_case(p.as_bytes())
}
#[inline]
pub fn istarts_b(s: &[u8], p: &str) -> bool {
    s.len() >= p.len() && s[..p.len()].eq_ignore_ascii_case(p.as_bytes())
}
/// Posicao de `n` em `h` (sem diferenciar maiusculas).
pub fn ifind(h: &str, n: &str) -> Option<usize> {
    ifind_b(h.as_bytes(), n)
}
pub fn ifind_b(h: &[u8], n: &str) -> Option<usize> {
    let nb = n.as_bytes();
    if nb.is_empty() {
        return Some(0);
    }
    if h.len() < nb.len() {
        return None;
    }
    (0..=h.len() - nb.len()).find(|&i| h[i..i + nb.len()].eq_ignore_ascii_case(nb))
}
#[inline]
pub fn icontains(h: &str, n: &str) -> bool {
    ifind(h, n).is_some()
}

/// `atoi` do C: espacos, sinal e digitos; o resto e ignorado.
pub fn atoi(s: &str) -> i32 {
    atoi_b(s.as_bytes())
}
pub fn atoi_b(s: &[u8]) -> i32 {
    let mut i = 0;
    while i < s.len() && is_ws(s[i]) {
        i += 1;
    }
    let mut neg = false;
    if i < s.len() && (s[i] == b'-' || s[i] == b'+') {
        neg = s[i] == b'-';
        i += 1;
    }
    let mut v: i64 = 0;
    while i < s.len() && s[i].is_ascii_digit() {
        v = (v * 10 + (s[i] - b'0') as i64).min(i32::MAX as i64);
        i += 1;
    }
    (if neg { -v } else { v }) as i32
}

/// `strtod` simplificado: devolve o numero e quantos bytes consumiu.
pub fn strtod(s: &str) -> (f64, usize) {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() && is_ws(b[i]) {
        i += 1;
    }
    let st = i;
    if i < b.len() && (b[i] == b'-' || b[i] == b'+') {
        i += 1;
    }
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let save = i;
        i += 1;
        if i < b.len() && (b[i] == b'-' || b[i] == b'+') {
            i += 1;
        }
        if i < b.len() && b[i].is_ascii_digit() {
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
        } else {
            i = save;
        }
    }
    match s[st..i].parse::<f64>() {
        Ok(v) => (v, i),
        Err(_) => (0.0, 0),
    }
}

/// Decodifica um codepoint UTF-8 em `s[*i..]` (com limite); invalido -> U+FFFD.
pub fn utf8_dec(s: &[u8], i: &mut usize) -> u32 {
    let b = s[*i];
    *i += 1;
    if b < 0x80 {
        return b as u32;
    }
    let (len, mut cp) = if b & 0xE0 == 0xC0 {
        (1, (b & 0x1F) as u32)
    } else if b & 0xF0 == 0xE0 {
        (2, (b & 0x0F) as u32)
    } else if b & 0xF8 == 0xF0 {
        (3, (b & 0x07) as u32)
    } else {
        return 0xFFFD;
    };
    for _ in 0..len {
        if *i >= s.len() {
            return 0xFFFD;
        }
        let c = s[*i];
        if c & 0xC0 != 0x80 {
            return 0xFFFD;
        }
        cp = (cp << 6) | (c & 0x3F) as u32;
        *i += 1;
    }
    cp
}

pub fn push_cp(out: &mut String, cp: u32) {
    out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
}

pub const W1252: [u16; 32] = [
    0x20AC, 0x81, 0x201A, 0x192, 0x201E, 0x2026, 0x2020, 0x2021, 0x2C6, 0x2030, 0x160, 0x2039, 0x152, 0x8D, 0x17D, 0x8F, 0x90, 0x2018,
    0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x2DC, 0x2122, 0x161, 0x203A, 0x153, 0x9D, 0x17E, 0x178,
];

/// windows-1252/latin-1 -> UTF-8 (paginas antigas).
pub fn from_latin1(s: &[u8]) -> String {
    let mut o = String::with_capacity(s.len() + s.len() / 4);
    for &c in s {
        let cp = if (0x80..0xA0).contains(&c) { W1252[(c - 0x80) as usize] as u32 } else { c as u32 };
        push_cp(&mut o, cp);
    }
    o
}

/// Bytes -> texto: UTF-8 valido passa direto; senao latin-1.
pub fn decode_text(b: &[u8], charset_latin1: bool) -> String {
    if charset_latin1 {
        return from_latin1(b);
    }
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => String::from_utf8_lossy(b).into_owned(),
    }
}

pub fn hash_str(s: &[u8]) -> u32 {
    let mut h: u32 = 2166136261;
    for &c in s {
        h ^= c as u32;
        h = h.wrapping_mul(16777619);
    }
    h
}

/// Nomes de tags e atributos: internados (vivem ate o fim do processo; o
/// conjunto e pequeno), o que deixa os nodos sem tempos de vida.
pub fn intern(s: &str) -> &'static str {
    static TAB: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let tab = TAB.get_or_init(|| Mutex::new(HashMap::new()));
    let mut t = tab.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(v) = t.get(s) {
        return v;
    }
    if t.len() > 200_000 {
        // nomes gerados sem fim (ataque): nao interna mais
        return Box::leak(s.to_string().into_boxed_str());
    }
    let v: &'static str = Box::leak(s.to_string().into_boxed_str());
    t.insert(s.to_string(), v);
    v
}
pub fn intern_lower(s: &str) -> &'static str {
    if s.bytes().any(|c| c.is_ascii_uppercase()) {
        intern(&s.to_ascii_lowercase())
    } else {
        intern(s)
    }
}

/// Recorta espacos (do conjunto do HTML) nas pontas.
pub fn trim_ws(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_ascii() && is_ws(c as u8))
}

/// Maior prefixo de `s` com no maximo `n` bytes, sem cortar um caractere.
pub fn prefix_bytes(s: &str, n: usize) -> &str {
    if s.len() <= n {
        return s;
    }
    let mut k = n;
    while k > 0 && !s.is_char_boundary(k) {
        k -= 1;
    }
    &s[..k]
}

/// Codifica um componente de URL (application/x-www-form-urlencoded).
pub fn url_encode_component(out: &mut String, s: &str) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &c in s.as_bytes() {
        if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'~') {
            out.push(c as char);
        } else if c == b' ' {
            out.push('+');
        } else {
            out.push('%');
            out.push(HEX[(c >> 4) as usize] as char);
            out.push(HEX[(c & 15) as usize] as char);
        }
    }
}

pub fn time_ms() -> u64 {
    use std::time::Instant;
    static T0: OnceLock<Instant> = OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_millis() as u64
}

pub fn unix_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn b64v(c: u8) -> Option<u32> {
    Some(match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' | b'-' => 62,
        b'/' | b'_' => 63,
        _ => return None,
    } as u32)
}

/// Base64 (padrao ou URL-safe); ignora o que nao e do alfabeto.
pub fn base64_decode(s: &[u8]) -> Vec<u8> {
    let mut o = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for &c in s {
        if let Some(v) = b64v(c) {
            acc = acc << 6 | v;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                o.push((acc >> bits) as u8);
            }
        }
    }
    o
}

pub fn base64_encode(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = String::with_capacity(b.len().div_ceil(3) * 4);
    for ch in b.chunks(3) {
        let n = (ch[0] as u32) << 16 | (*ch.get(1).unwrap_or(&0) as u32) << 8 | *ch.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            if k <= ch.len() {
                o.push(T[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                o.push('=');
            }
        }
    }
    o
}

/// Decodifica %xx.
pub fn percent_decode(s: &[u8]) -> Vec<u8> {
    let mut o = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'%' && i + 2 < s.len() {
            let h = |c: u8| (c as char).to_digit(16);
            if let (Some(a), Some(b)) = (h(s[i + 1]), h(s[i + 2])) {
                o.push((a * 16 + b) as u8);
                i += 3;
                continue;
            }
        }
        o.push(s[i]);
        i += 1;
    }
    o
}

/// data:[tipo][;base64],conteudo -> (tipo, bytes)
pub fn data_url(url: &str) -> Option<(String, Vec<u8>)> {
    if !istarts(url, "data:") {
        return None;
    }
    let comma = url.find(',')?;
    let meta = &url[5..comma];
    let body = &url.as_bytes()[comma + 1..];
    let b64 = meta.to_ascii_lowercase().contains(";base64");
    let mime = meta.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let bytes = if b64 { base64_decode(&percent_decode(body)) } else { percent_decode(body) };
    Some((if mime.is_empty() { "text/plain".into() } else { mime }, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn data_urls() {
        assert_eq!(data_url("data:text/plain;base64,T2zDoQ==").unwrap().1, "Olá".as_bytes());
        assert_eq!(data_url("data:,a%20b").unwrap(), ("text/plain".into(), b"a b".to_vec()));
        assert_eq!(base64_encode(b"Ola!"), "T2xhIQ==");
        assert_eq!(base64_decode(base64_encode(b"xyz12").as_bytes()), b"xyz12");
    }
    #[test]
    fn basics() {
        assert_eq!(atoi("  -42px"), -42);
        assert!(istarts("HTTPS://x", "https://"));
        assert_eq!(ifind("abcDEF", "def"), Some(3));
        let mut i = 0;
        assert_eq!(utf8_dec("é".as_bytes(), &mut i), 0xE9);
        assert_eq!(from_latin1(&[0x80, b'a']), "€a");
        assert_eq!(strtod("1.5 / 2").0, 1.5);
    }
}
