//! Valores CSS: numeros, cores, comprimentos (calc/min/max/clamp), var() e a
//! aplicacao de cada propriedade sobre o estilo.

use super::*;
use crate::dom::{Doc, NodeId};
use crate::gfx::mix;
use crate::util::{atoi, icontains, ieq, istarts, push_cp};

/// Numero com fracao -> x1000 (inteiro).
pub(crate) fn parse_num(s: &[u8], i: &mut usize) -> Option<i32> {
    let n = s.len();
    let mut k = *i;
    let mut neg = false;
    if k < n && (s[k] == b'-' || s[k] == b'+') {
        neg = s[k] == b'-';
        k += 1;
    }
    let (mut ip, mut fp, mut fd, mut any) = (0i64, 0i64, 0, false);
    while k < n && s[k].is_ascii_digit() {
        if ip < 100_000_000 {
            ip = ip * 10 + (s[k] - b'0') as i64;
        }
        k += 1;
        any = true;
    }
    if k < n && s[k] == b'.' && k + 1 < n && s[k + 1].is_ascii_digit() {
        k += 1;
        while k < n && s[k].is_ascii_digit() {
            if fd < 3 {
                fp = fp * 10 + (s[k] - b'0') as i64;
                fd += 1;
            }
            k += 1;
            any = true;
        }
    }
    if !any {
        return None;
    }
    while fd < 3 {
        fp *= 10;
        fd += 1;
    }
    let mut v = ip * 1000 + fp;
    if k < n && (s[k] == b'e' || s[k] == b'E') && k + 1 < n && (s[k + 1].is_ascii_digit() || s[k + 1] == b'-' || s[k + 1] == b'+') {
        k += 1;
        let mut en = false;
        let mut e = 0;
        if s[k] == b'-' || s[k] == b'+' {
            en = s[k] == b'-';
            k += 1;
        }
        while k < n && s[k].is_ascii_digit() {
            e = e * 10 + (s[k] - b'0') as i32;
            k += 1;
        }
        while e > 0 {
            if en {
                v /= 10;
            } else if v < 100_000_000_000 {
                v *= 10;
            }
            e -= 1;
        }
    }
    *i = k;
    Some((if neg { -v } else { v }) as i32)
}

fn hexv(c: u8) -> i32 {
    (c as char).to_digit(16).map(|v| v as i32).unwrap_or(-1)
}
#[inline]
pub(crate) fn clamp255(v: i32) -> i32 {
    v.clamp(0, 255)
}

fn hsl_to_rgb(h: i32, s: i32, l: i32) -> u32 {
    let h = h.rem_euclid(360);
    let c = (1000 - (2 * l - 1000).abs()) * s / 1000;
    let hp = h * 1000 / 60;
    let m2 = (hp % 2000 - 1000).abs();
    let x = c * (1000 - m2) / 1000;
    let (r, g, b) = if h < 60 {
        (c, x, 0)
    } else if h < 120 {
        (x, c, 0)
    } else if h < 180 {
        (0, c, x)
    } else if h < 240 {
        (0, x, c)
    } else if h < 300 {
        (x, 0, c)
    } else {
        (c, 0, x)
    };
    let m = l - c / 2;
    ((clamp255((r + m) * 255 / 1000) as u32) << 16) | ((clamp255((g + m) * 255 / 1000) as u32) << 8) | clamp255((b + m) * 255 / 1000) as u32
}

fn srgb_gamma(x: f64) -> f64 {
    if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}
fn pack_rgb(r: f64, g: f64, b: f64) -> u32 {
    let f = |v: f64| clamp255((srgb_gamma(v) * 255.0 + 0.5) as i32) as u32;
    (f(r) << 16) | (f(g) << 8) | f(b)
}
fn oklab_rgb(l: f64, a: f64, b: f64) -> u32 {
    let l_ = l + 0.3963377774 * a + 0.2158037573 * b;
    let m_ = l - 0.1055613458 * a - 0.0638541728 * b;
    let s_ = l - 0.0894841775 * a - 1.2914855480 * b;
    let (l, m, s) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    pack_rgb(
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    )
}
fn lab_rgb(l: f64, a: f64, b: f64) -> u32 {
    let fy = (l + 16.0) / 116.0;
    let fx = fy + a / 500.0;
    let fz = fy - b / 200.0;
    let e = 216.0 / 24389.0;
    let k = 24389.0 / 27.0;
    let x = (if fx * fx * fx > e { fx * fx * fx } else { (116.0 * fx - 16.0) / k }) * 0.96422;
    let y = if l > k * e { fy * fy * fy } else { l / k };
    let z = (if fz * fz * fz > e { fz * fz * fz } else { (116.0 * fz - 16.0) / k }) * 0.82521;
    pack_rgb(
        3.1338561 * x - 1.6168667 * y - 0.4906146 * z,
        -0.9787684 * x + 1.9161415 * y + 0.0334540 * z,
        0.0719453 * x - 0.2289914 * y + 1.4052427 * z,
    )
}

const COLORS: &[(&str, u32)] = &[
    ("aliceblue", 0xF0F8FF),
    ("antiquewhite", 0xFAEBD7),
    ("aqua", 0x00FFFF),
    ("aquamarine", 0x7FFFD4),
    ("azure", 0xF0FFFF),
    ("beige", 0xF5F5DC),
    ("bisque", 0xFFE4C4),
    ("black", 0x000000),
    ("blanchedalmond", 0xFFEBCD),
    ("blue", 0x0000FF),
    ("blueviolet", 0x8A2BE2),
    ("brown", 0xA52A2A),
    ("burlywood", 0xDEB887),
    ("cadetblue", 0x5F9EA0),
    ("chartreuse", 0x7FFF00),
    ("chocolate", 0xD2691E),
    ("coral", 0xFF7F50),
    ("cornflowerblue", 0x6495ED),
    ("cornsilk", 0xFFF8DC),
    ("crimson", 0xDC143C),
    ("cyan", 0x00FFFF),
    ("darkblue", 0x00008B),
    ("darkcyan", 0x008B8B),
    ("darkgoldenrod", 0xB8860B),
    ("darkgray", 0xA9A9A9),
    ("darkgreen", 0x006400),
    ("darkgrey", 0xA9A9A9),
    ("darkkhaki", 0xBDB76B),
    ("darkmagenta", 0x8B008B),
    ("darkolivegreen", 0x556B2F),
    ("darkorange", 0xFF8C00),
    ("darkorchid", 0x9932CC),
    ("darkred", 0x8B0000),
    ("darksalmon", 0xE9967A),
    ("darkseagreen", 0x8FBC8F),
    ("darkslateblue", 0x483D8B),
    ("darkslategray", 0x2F4F4F),
    ("darkslategrey", 0x2F4F4F),
    ("darkturquoise", 0x00CED1),
    ("darkviolet", 0x9400D3),
    ("deeppink", 0xFF1493),
    ("deepskyblue", 0x00BFFF),
    ("dimgray", 0x696969),
    ("dimgrey", 0x696969),
    ("dodgerblue", 0x1E90FF),
    ("firebrick", 0xB22222),
    ("floralwhite", 0xFFFAF0),
    ("forestgreen", 0x228B22),
    ("fuchsia", 0xFF00FF),
    ("gainsboro", 0xDCDCDC),
    ("ghostwhite", 0xF8F8FF),
    ("gold", 0xFFD700),
    ("goldenrod", 0xDAA520),
    ("gray", 0x808080),
    ("green", 0x008000),
    ("greenyellow", 0xADFF2F),
    ("grey", 0x808080),
    ("honeydew", 0xF0FFF0),
    ("hotpink", 0xFF69B4),
    ("indianred", 0xCD5C5C),
    ("indigo", 0x4B0082),
    ("ivory", 0xFFFFF0),
    ("khaki", 0xF0E68C),
    ("lavender", 0xE6E6FA),
    ("lavenderblush", 0xFFF0F5),
    ("lawngreen", 0x7CFC00),
    ("lemonchiffon", 0xFFFACD),
    ("lightblue", 0xADD8E6),
    ("lightcoral", 0xF08080),
    ("lightcyan", 0xE0FFFF),
    ("lightgoldenrodyellow", 0xFAFAD2),
    ("lightgray", 0xD3D3D3),
    ("lightgreen", 0x90EE90),
    ("lightgrey", 0xD3D3D3),
    ("lightpink", 0xFFB6C1),
    ("lightsalmon", 0xFFA07A),
    ("lightseagreen", 0x20B2AA),
    ("lightskyblue", 0x87CEFA),
    ("lightslategray", 0x778899),
    ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xB0C4DE),
    ("lightyellow", 0xFFFFE0),
    ("lime", 0x00FF00),
    ("limegreen", 0x32CD32),
    ("linen", 0xFAF0E6),
    ("magenta", 0xFF00FF),
    ("maroon", 0x800000),
    ("mediumaquamarine", 0x66CDAA),
    ("mediumblue", 0x0000CD),
    ("mediumorchid", 0xBA55D3),
    ("mediumpurple", 0x9370DB),
    ("mediumseagreen", 0x3CB371),
    ("mediumslateblue", 0x7B68EE),
    ("mediumspringgreen", 0x00FA9A),
    ("mediumturquoise", 0x48D1CC),
    ("mediumvioletred", 0xC71585),
    ("midnightblue", 0x191970),
    ("mintcream", 0xF5FFFA),
    ("mistyrose", 0xFFE4E1),
    ("moccasin", 0xFFE4B5),
    ("navajowhite", 0xFFDEAD),
    ("navy", 0x000080),
    ("oldlace", 0xFDF5E6),
    ("olive", 0x808000),
    ("olivedrab", 0x6B8E23),
    ("orange", 0xFFA500),
    ("orangered", 0xFF4500),
    ("orchid", 0xDA70D6),
    ("palegoldenrod", 0xEEE8AA),
    ("palegreen", 0x98FB98),
    ("paleturquoise", 0xAFEEEE),
    ("palevioletred", 0xDB7093),
    ("papayawhip", 0xFFEFD5),
    ("peachpuff", 0xFFDAB9),
    ("peru", 0xCD853F),
    ("pink", 0xFFC0CB),
    ("plum", 0xDDA0DD),
    ("powderblue", 0xB0E0E6),
    ("purple", 0x800080),
    ("rebeccapurple", 0x663399),
    ("red", 0xFF0000),
    ("rosybrown", 0xBC8F8F),
    ("royalblue", 0x4169E1),
    ("saddlebrown", 0x8B4513),
    ("salmon", 0xFA8072),
    ("sandybrown", 0xF4A460),
    ("seagreen", 0x2E8B57),
    ("seashell", 0xFFF5EE),
    ("sienna", 0xA0522D),
    ("silver", 0xC0C0C0),
    ("skyblue", 0x87CEEB),
    ("slateblue", 0x6A5ACD),
    ("slategray", 0x708090),
    ("slategrey", 0x708090),
    ("snow", 0xFFFAFA),
    ("springgreen", 0x00FF7F),
    ("steelblue", 0x4682B4),
    ("tan", 0xD2B48C),
    ("teal", 0x008080),
    ("thistle", 0xD8BFD8),
    ("tomato", 0xFF6347),
    ("turquoise", 0x40E0D0),
    ("violet", 0xEE82EE),
    ("wheat", 0xF5DEB3),
    ("white", 0xFFFFFF),
    ("whitesmoke", 0xF5F5F5),
    ("yellow", 0xFFFF00),
    ("yellowgreen", 0x9ACD32),
    ("canvas", 0xFFFFFF),
    ("canvastext", 0x000000),
    ("linktext", 0x0000EE),
    ("visitedtext", 0x551A8B),
    ("buttonface", 0xEFEFEF),
    ("buttontext", 0x000000),
    ("buttonborder", 0x767676),
    ("field", 0xFFFFFF),
    ("fieldtext", 0x000000),
    ("graytext", 0x808080),
    ("highlight", 0x3390FF),
    ("highlighttext", 0xFFFFFF),
    ("window", 0xFFFFFF),
    ("windowtext", 0x000000),
];

/// Cor CSS -> 0xAARRGGBB (None se invalida).
pub fn parse_color(s: &str) -> Option<u32> {
    let s = s.trim_matches(|c: char| c.is_ascii() && is_ws(c as u8));
    let b = s.as_bytes();
    let n = b.len();
    if n == 0 {
        return None;
    }
    if b[0] == b'#' {
        let d: Vec<i32> = b[1..].iter().take(9).map(|&c| hexv(c)).collect();
        if d.iter().any(|&x| x < 0) {
            return None;
        }
        let k = d.len();
        let (r, g, bl, mut a) = match k {
            3 | 4 => (d[0] * 17, d[1] * 17, d[2] * 17, if k == 4 { d[3] * 17 } else { 255 }),
            6 | 8 => (d[0] * 16 + d[1], d[2] * 16 + d[3], d[4] * 16 + d[5], if k == 8 { d[6] * 16 + d[7] } else { 255 }),
            _ => return None,
        };
        a &= 255;
        return Some(((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | bl as u32);
    }
    if ieq(s, "transparent") {
        return Some(0);
    }
    let fnl = b.iter().position(|&c| c == b'(').unwrap_or(n);
    let fname = &s[..fnl];
    if fnl < n && (ieq(fname, "light-dark") || ieq(fname, "color-mix")) {
        let mut args: Vec<&str> = Vec::new();
        let (mut d, mut st) = (0, fnl + 1);
        for i in fnl + 1..n {
            if args.len() >= 3 {
                break;
            }
            match b[i] {
                b'(' => d += 1,
                b')' => {
                    if d == 0 {
                        args.push(sub(s, st, i));
                        break;
                    }
                    d -= 1;
                }
                b',' if d == 0 => {
                    args.push(sub(s, st, i));
                    st = i + 1;
                }
                _ => {}
            }
        }
        if ieq(fname, "light-dark") {
            return args.first().and_then(|a| parse_color(a));
        }
        if args.len() < 3 {
            return None;
        }
        let mut cols = [0u32; 2];
        let mut pcs = [-1i32; 2];
        for k in 1..=2 {
            let a = args[k].trim_end();
            let mut col_s = a;
            let mut pc = -1;
            if a.ends_with('%') {
                if let Some(sp) = a.rfind(' ') {
                    let mut j = 0;
                    if let Some(v) = parse_num(&a.as_bytes()[sp + 1..], &mut j) {
                        pc = v / 1000;
                    }
                    col_s = &a[..sp];
                }
            }
            cols[k - 1] = parse_color(col_s)?;
            pcs[k - 1] = pc;
        }
        let mut p1 = pcs[0];
        if p1 < 0 {
            p1 = if pcs[1] >= 0 { 100 - pcs[1] } else { 50 };
        }
        let w = (p1.clamp(0, 100) * 255 / 100) as u32;
        let (a1, a2) = (cols[0] >> 24, cols[1] >> 24);
        return Some((((a1 * w + a2 * (255 - w)) / 255) << 24) | mix(cols[1] & 0xFFFFFF, cols[0] & 0xFFFFFF, w));
    }
    let modern = ["oklch", "oklab", "lab", "lch", "hwb", "color"].iter().any(|f| ieq(fname, f));
    if fnl < n && modern {
        let mut i = fnl + 1;
        if ieq(fname, "color") {
            while i < n && is_ws(b[i]) {
                i += 1;
            }
            if !istarts_b(&b[i..], "srgb") {
                return None;
            }
            i += 4;
            if i < n && b[i] == b'-' {
                return None;
            }
        }
        let mut v = [0i32, 0, 0, 1000];
        let mut pct = [false; 4];
        let mut k = 0;
        while i < n && k < 4 {
            while i < n && (is_ws(b[i]) || b[i] == b',' || b[i] == b'/') {
                i += 1;
            }
            if i >= n || b[i] == b')' {
                break;
            }
            if istarts_b(&b[i..], "none") {
                v[k] = 0;
                k += 1;
                i += 4;
                continue;
            }
            v[k] = parse_num(b, &mut i)?;
            if i < n && b[i] == b'%' {
                pct[k] = true;
                i += 1;
            }
            while i < n && b[i].is_ascii_lowercase() {
                i += 1;
            }
            k += 1;
        }
        if k < 3 {
            return None;
        }
        let a = clamp255(if pct[3] { v[3] * 255 / 100000 } else { v[3] * 255 / 1000 }) as u32;
        let (x, y, z) = (v[0] as f64 / 1000.0, v[1] as f64 / 1000.0, v[2] as f64 / 1000.0);
        let col = if ieq(fname, "oklch") || ieq(fname, "oklab") {
            let l = if pct[0] { x / 100.0 } else { x };
            if ieq(fname, "oklch") {
                let c = if pct[1] { y * 0.4 / 100.0 } else { y };
                let h = z * std::f64::consts::PI / 180.0;
                oklab_rgb(l, c * h.cos(), c * h.sin())
            } else {
                oklab_rgb(l, if pct[1] { y * 0.4 / 100.0 } else { y }, if pct[2] { z * 0.4 / 100.0 } else { z })
            }
        } else if ieq(fname, "lch") {
            let c = if pct[1] { y * 1.5 } else { y };
            let h = z * std::f64::consts::PI / 180.0;
            lab_rgb(x, c * h.cos(), c * h.sin())
        } else if ieq(fname, "lab") {
            lab_rgb(x, if pct[1] { y * 1.25 } else { y }, if pct[2] { z * 1.25 } else { z })
        } else if ieq(fname, "hwb") {
            let (w, bl) = (y / 100.0, z / 100.0);
            if w + bl >= 1.0 {
                let g = clamp255((w / (w + bl) * 255.0) as i32) as u32;
                (g << 16) | (g << 8) | g
            } else {
                let c = hsl_to_rgb(v[0] / 1000, 1000, 500);
                let f = 1.0 - w - bl;
                let ch = |sh: u32| clamp255((((c >> sh) & 255) as f64 * f + w * 255.0) as i32) as u32;
                (ch(16) << 16) | (ch(8) << 8) | ch(0)
            }
        } else {
            let r = if pct[0] { x / 100.0 } else { x };
            let g = if pct[1] { y / 100.0 } else { y };
            let bb = if pct[2] { z / 100.0 } else { z };
            let f = |v: f64| clamp255((v * 255.0 + 0.5) as i32) as u32;
            (f(r) << 16) | (f(g) << 8) | f(bb)
        };
        return Some((a << 24) | col);
    }
    if fnl < n {
        let rgb = ieq(fname, "rgb") || ieq(fname, "rgba");
        let hsl = ieq(fname, "hsl") || ieq(fname, "hsla");
        if !rgb && !hsl {
            return None;
        }
        let mut v = [0i32, 0, 0, 1000];
        let mut pct = [false; 4];
        let mut k = 0;
        let mut i = fnl + 1;
        while i < n && k < 4 {
            while i < n && (is_ws(b[i]) || b[i] == b',' || b[i] == b'/') {
                i += 1;
            }
            if i >= n || b[i] == b')' {
                break;
            }
            match parse_num(b, &mut i) {
                Some(x) => v[k] = x,
                None => {
                    if istarts_b(&b[i..], "none") {
                        v[k] = 0;
                        i += 4;
                        k += 1;
                        continue;
                    }
                    return None;
                }
            }
            if i < n && b[i] == b'%' {
                pct[k] = true;
                i += 1;
            }
            while i < n && b[i].is_ascii_lowercase() {
                i += 1;
            }
            k += 1;
        }
        if k < 3 {
            return None;
        }
        let a = if k == 4 { clamp255(if pct[3] { v[3] * 255 / 100000 } else { v[3] * 255 / 1000 }) as u32 } else { 255 };
        let col = if rgb {
            let c: Vec<u32> = (0..3).map(|j| clamp255(if pct[j] { v[j] * 255 / 100000 } else { v[j] / 1000 }) as u32).collect();
            (c[0] << 16) | (c[1] << 8) | c[2]
        } else {
            hsl_to_rgb(v[0] / 1000, v[1] / 100, v[2] / 100)
        };
        return Some((a << 24) | col);
    }
    COLORS.iter().find(|(nm, _)| ieq(s, nm)).map(|(_, c)| 0xFF000000 | c)
}

// ------------------------------------------------------------ contexto
pub(crate) struct Ctx<'a> {
    pub st: &'a mut Style,
    pub parent: &'a Style,
    pub doc: &'a Doc,
    pub el: NodeId,
    pub root_fs: i32,
    /// URL da folha (url())
    pub base: Option<String>,
}

impl Ctx<'_> {
    fn fs(&self) -> i32 {
        self.st.font_size
    }
}

/// Soma de produtos: a [*|/ k] (+|- b ...)
fn parse_calc(c: &Ctx, s: &[u8], i: &mut usize, fs: i32) -> Option<Len> {
    let n = s.len();
    let mut acc = Len::px(0);
    let mut sign = 1;
    // um termo so (ex.: calc(min(100%, 80rem))) sai inteiro; somado, min/max misto
    // vira a heuristica antiga (px no min, % no max)
    let mut nterms = 0;
    let mut first = Len::px(0);
    let flat = |l: Len| match l.lim {
        1 => Len::px(l.px),
        2 => Len { px: 0, pct: l.pct, kind: L_VAL, lim: 0 },
        _ => l,
    };
    loop {
        while *i < n && is_ws(s[*i]) {
            *i += 1;
        }
        if *i >= n || s[*i] == b')' || s[*i] == b',' {
            break;
        }
        let mut t = if s[*i] == b'(' {
            *i += 1;
            let t = parse_calc(c, s, i, fs)?;
            if *i < n && s[*i] == b')' {
                *i += 1;
            }
            t
        } else {
            parse_len_at(c, s, i, fs)?
        };
        loop {
            while *i < n && is_ws(s[*i]) {
                *i += 1;
            }
            if *i < n && (s[*i] == b'*' || s[*i] == b'/') {
                let op = s[*i];
                *i += 1;
                while *i < n && is_ws(s[*i]) {
                    *i += 1;
                }
                let mut j = *i;
                let k = parse_num(s, &mut j)?;
                if j < n && (s[j] == b'%' || s[j].is_ascii_lowercase()) {
                    // 2 * 10px: o outro lado tem unidade
                    let u = parse_len_at(c, s, i, fs)?;
                    let m = t.px as i64;
                    t.px = (u.px as i64 * m) as i32;
                    t.pct = (u.pct as i64 * m) as i32;
                    t.lim = u.lim;
                    continue;
                }
                *i = j;
                if op == b'*' {
                    t.px = (t.px as i64 * k as i64 / 1000) as i32;
                    t.pct = (t.pct as i64 * k as i64 / 1000) as i32;
                } else if k != 0 {
                    t.px = (t.px as i64 * 1000 / k as i64) as i32;
                    t.pct = (t.pct as i64 * 1000 / k as i64) as i32;
                }
            } else {
                break;
            }
        }
        nterms += 1;
        if nterms == 1 && sign == 1 {
            first = t;
        }
        let t = flat(t);
        acc.px += sign * t.px;
        acc.pct += sign * t.pct;
        while *i < n && is_ws(s[*i]) {
            *i += 1;
        }
        if *i < n && s[*i] == b'+' {
            sign = 1;
            *i += 1;
        } else if *i < n && s[*i] == b'-' && !(*i + 1 < n && s[*i + 1].is_ascii_digit() && *i > 0 && !is_ws(s[*i - 1])) {
            sign = -1;
            *i += 1;
        } else {
            break;
        }
    }
    if nterms == 1 && first.lim != 0 {
        return Some(first);
    }
    Some(acc)
}

/// Comprimento em s[*i..]; aceita px em rem % vw vh pt..., calc()/min()/max()/clamp().
fn parse_len_at(c: &Ctx, s: &[u8], i: &mut usize, fs: i32) -> Option<Len> {
    let n = s.len();
    while *i < n && is_ws(s[*i]) {
        *i += 1;
    }
    if *i >= n {
        return None;
    }
    let p = &s[*i..];
    if istarts_b(p, "auto") {
        *i += 4;
        return Some(Len::AUTO);
    }
    if istarts_b(p, "none") {
        *i += 4;
        return Some(Len::NONE);
    }
    let fl = p.iter().take_while(|&&x| x.is_ascii_lowercase() || x == b'-').count();
    if fl > 0 && fl < p.len() && p[fl] == b'(' {
        let is_calc = istarts_b(p, "calc(") || istarts_b(p, "-webkit-calc(");
        let is_min = istarts_b(p, "min(");
        let is_max = istarts_b(p, "max(");
        let is_clamp = istarts_b(p, "clamp(");
        if !is_calc && !is_min && !is_max && !is_clamp {
            return None;
        }
        *i += fl + 1;
        let mut args: Vec<Len> = Vec::new();
        loop {
            let a = parse_calc(c, s, i, fs)?;
            if args.len() < 3 {
                args.push(a);
            }
            while *i < n && is_ws(s[*i]) {
                *i += 1;
            }
            if *i < n && s[*i] == b',' {
                *i += 1;
                continue;
            }
            break;
        }
        if *i < n && s[*i] == b')' {
            *i += 1;
        }
        let mut r = args[0];
        let pure = |l: &Len| l.lim == 0 && (l.pct == 0 || l.px == 0);
        if (is_min || is_max) && args.len() == 2 && pure(&args[0]) && pure(&args[1]) && (args[0].pct == 0) != (args[1].pct == 0) {
            // min(100%, 1280px): decide na hora, com a largura do bloco
            let (a, b) = if args[0].pct == 0 { (args[0], args[1]) } else { (args[1], args[0]) };
            return Some(Len { px: a.px, pct: b.pct, kind: L_VAL, lim: if is_min { 1 } else { 2 } });
        }
        if is_min || is_max {
            // sem conhecer o bloco: compara so os px puros; mistura -> heuristica
            for &bb in &args[1..] {
                if r.pct == 0 && bb.pct == 0 {
                    if if is_min { bb.px < r.px } else { bb.px > r.px } {
                        r = bb;
                    }
                } else if (is_min && bb.pct == 0) || (is_max && bb.pct != 0 && r.pct == 0) {
                    r = bb;
                }
            }
        } else if is_clamp && args.len() == 3 {
            r = args[1];
            if r.pct == 0 && args[0].pct == 0 && r.px < args[0].px {
                r = args[0];
            }
            if r.pct == 0 && args[2].pct == 0 && r.px > args[2].px {
                r = args[2];
            }
        }
        r.kind = L_VAL;
        return Some(r);
    }
    if istarts_b(p, "var(") {
        return None;
    }
    let v = parse_num(s, i)?;
    let p = &s[*i..];
    if !p.is_empty() && p[0] == b'%' {
        *i += 1;
        return Some(Len { px: 0, pct: v / 10, kind: L_VAL, lim: 0 });
    }
    let ul = p.iter().take_while(|x| x.is_ascii_alphabetic()).count();
    let u = &p[..ul];
    let (vw, vh) = (vw() as i64, vh() as i64);
    let v64 = v as i64;
    let px: i64 = if ul == 0 || ieq_b(u, "px") || ieq_b(u, "fr") {
        v64 / 1000
    } else if ieq_b(u, "em") {
        v64 * fs as i64 / 1000
    } else if ieq_b(u, "rem") {
        v64 * c.root_fs as i64 / 1000
    } else if ieq_b(u, "ex") || ieq_b(u, "ch") {
        v64 * fs as i64 / 2000
    } else if ieq_b(u, "vw") || ieq_b(u, "dvw") || ieq_b(u, "svw") || ieq_b(u, "lvw") {
        v64 * vw / 100000
    } else if ieq_b(u, "vh") || ieq_b(u, "dvh") || ieq_b(u, "svh") || ieq_b(u, "lvh") {
        v64 * vh / 100000
    } else if ieq_b(u, "vmin") {
        v64 * vw.min(vh) / 100000
    } else if ieq_b(u, "vmax") {
        v64 * vw.max(vh) / 100000
    } else if ieq_b(u, "pt") {
        v64 * 4 / 3000
    } else if ieq_b(u, "pc") {
        v64 * 16 / 1000
    } else if ieq_b(u, "in") {
        v64 * 96 / 1000
    } else if ieq_b(u, "cm") {
        v64 * 96 / 2540
    } else if ieq_b(u, "mm") {
        v64 * 96 / 25400
    } else {
        return None;
    };
    *i += ul;
    Some(Len { px: px.clamp(-(1 << 30), 1 << 30) as i32, pct: 0, kind: L_VAL, lim: 0 })
}

fn parse_len_fs(c: &Ctx, v: &str, fs: i32) -> Option<Len> {
    let s = v.as_bytes();
    let mut i = 0;
    let l = parse_len_at(c, s, &mut i, fs)?;
    while i < s.len() && is_ws(s[i]) {
        i += 1;
    }
    if i == s.len() {
        Some(l)
    } else {
        None
    }
}
/// letter-spacing em 1/64 px: a fracao importa (-.055em a 56px = -3,08px,
/// que em 18 letras ja muda a quebra de linha).
fn letter_spacing64(c: &Ctx, v: &str) -> i32 {
    let s = v.trim().as_bytes();
    let mut i = 0;
    let r = match parse_num(s, &mut i) {
        Some(n) => {
            let n = n as i64;
            let u = &s[i..];
            if ieq_b(u, "px") || (u.is_empty() && n == 0) {
                Some(n * 64 / 1000)
            } else if ieq_b(u, "em") {
                Some(n * c.fs() as i64 * 64 / 1000)
            } else if ieq_b(u, "rem") {
                Some(n * c.root_fs as i64 * 64 / 1000)
            } else {
                None
            }
        }
        None => None,
    };
    let r = r.or_else(|| parse_len(c, v).filter(|l| l.kind == L_VAL && l.pct == 0).map(|l| l.px as i64 * 64));
    r.unwrap_or(0).clamp(-500 * 64, 500 * 64) as i32
}
pub(crate) fn parse_len(c: &Ctx, v: &str) -> Option<Len> {
    parse_len_fs(c, v, c.fs())
}
fn parse_len_prefix(c: &Ctx, v: &str) -> Option<Len> {
    let mut i = 0;
    parse_len_at(c, v.as_bytes(), &mut i, c.fs())
}

/// Divide um valor em tokens no nivel de cima (respeita parenteses).
pub(crate) fn split_tokens(s: &str, max: usize) -> Vec<&str> {
    let b = s.as_bytes();
    let n = b.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i < n && out.len() < max {
        while i < n && (is_ws(b[i]) || b[i] == b',') {
            i += 1;
        }
        if i >= n {
            break;
        }
        let t0 = i;
        let mut depth = 0;
        let mut q = 0u8;
        while i < n {
            let ch = b[i];
            if q != 0 {
                if ch == q {
                    q = 0;
                }
            } else if ch == b'"' || ch == b'\'' {
                q = ch;
            } else if ch == b'(' {
                depth += 1;
            } else if ch == b')' {
                depth -= 1;
            } else if depth <= 0 && (is_ws(ch) || ch == b',') {
                break;
            }
            i += 1;
        }
        out.push(sub(s, t0, i));
    }
    out
}

// ---------------------------------------------------------------- var()
pub(crate) fn expand_vars(st: &Style, s: &str, out: &mut String, depth: u32) -> bool {
    if depth > 8 {
        return false;
    }
    let b = s.as_bytes();
    let n = b.len();
    let mut i = 0;
    let mut last = 0;
    while i < n {
        if i + 4 <= n && istarts_b(&b[i..], "var(") {
            out.push_str(sub(s, last, i));
            let mut j = i + 4;
            let mut d = 1;
            while j < n && d > 0 {
                if b[j] == b'(' {
                    d += 1;
                } else if b[j] == b')' {
                    d -= 1;
                }
                j += 1;
            }
            let (mut a0, a1) = (i + 4, j.saturating_sub(1).max(i + 4));
            while a0 < a1 && is_ws(b[a0]) {
                a0 += 1;
            }
            let mut ne = a0;
            while ne < a1 && b[ne] != b',' && !is_ws(b[ne]) {
                ne += 1;
            }
            match st.var(sub(s, a0, ne)) {
                Some(v) => {
                    if !expand_vars(st, &v, out, depth + 1) {
                        return false;
                    }
                }
                None => {
                    let mut cm = ne;
                    while cm < a1 && b[cm] != b',' {
                        cm += 1;
                    }
                    if cm >= a1 {
                        return false; // sem valor e sem fallback
                    }
                    if !expand_vars(st, sub(s, cm + 1, a1), out, depth + 1) {
                        return false;
                    }
                }
            }
            i = j;
            last = j;
            continue;
        }
        i += 1;
    }
    out.push_str(sub(s, last, n));
    true
}

// ---------------------------------------------------------------- fontes
fn font_kw(s: &str, parent: i32) -> i32 {
    const K: &[(&str, i32)] = &[
        ("xx-small", 9),
        ("x-small", 10),
        ("small", 13),
        ("medium", 16),
        ("large", 18),
        ("x-large", 24),
        ("xx-large", 32),
        ("xxx-large", 48),
    ];
    if let Some((_, v)) = K.iter().find(|(k, _)| ieq(s, k)) {
        return *v;
    }
    if ieq(s, "smaller") {
        return parent * 5 / 6;
    }
    if ieq(s, "larger") {
        return parent * 6 / 5;
    }
    -1
}
pub(crate) fn set_font_size(c: &mut Ctx, v: &str) {
    let parent = c.parent.font_size;
    let k = font_kw(v, parent);
    if k > 0 {
        c.st.font_size = k;
        return;
    }
    if ieq(v, "inherit") {
        c.st.font_size = parent;
        return;
    }
    // em relativo ao pai
    if let Some(l) = parse_len_fs(c, v, parent) {
        if l.kind == L_VAL {
            let px = l.res(parent).clamp(1, 400);
            c.st.font_size = px;
        }
    }
}
fn set_weight(st: &mut Style, v: &str, parent: &Style) {
    let pw = if parent.weight != 0 { parent.weight as i32 } else { 400 };
    let mut w = if st.weight != 0 { st.weight as i32 } else { 400 };
    if ieq(v, "bold") {
        w = 700;
    } else if ieq(v, "normal") {
        w = 400;
    } else if ieq(v, "bolder") {
        w = if pw < 350 {
            400
        } else if pw < 550 {
            700
        } else {
            900
        };
    } else if ieq(v, "lighter") {
        w = if pw < 550 {
            100
        } else if pw < 750 {
            400
        } else {
            700
        };
    } else if ieq(v, "inherit") {
        w = pw;
    } else if v.as_bytes().first().is_some_and(|c| (b'1'..=b'9').contains(c)) {
        w = atoi(v).clamp(1, 1000);
    }
    st.weight = w as u16;
    st.bold = w >= 600;
}

/// Fonte padrao (sem font-family): Times New Roman no Windows, como Chrome,
/// Edge e Firefox; a serif do fontconfig no Linux/Pulsar.
pub const FAM_DEFAULT: u8 = if cfg!(windows) { FAM_TIMES } else { FAM_SERIF };

/// Familias resolvidas para as fontes do sistema. No Windows segue o que o
/// Chrome usa: sans-serif = Arial, serif = Times New Roman, system-ui =
/// Segoe UI; nomes de fontes que o Windows nao tem (Roboto, Ubuntu...) ficam
/// de fora para a lista do site seguir ate a proxima, como no Chrome.
fn builtin_family(f: &str) -> Option<u8> {
    // -apple-system, BlinkMacSystemFont e ui-* o Chrome so reconhece no macOS:
    // fora dele a lista do site segue para a proxima fonte
    const COMMON: &[(&str, u8)] = &[
        ("system-ui", FAM_SANS),
        ("segoe ui", FAM_SANS),
        ("georgia", FAM_SERIF),
        ("monospace", FAM_MONO),
        ("courier new", FAM_MONO),
        ("consolas", FAM_MONO),
        ("arial", FAM_ARIAL),
        ("helvetica", FAM_ARIAL), // substituta do sistema (FontSubstitutes)
        ("times", FAM_TIMES),
        ("times new roman", FAM_TIMES),
    ];
    #[cfg(windows)]
    const PLAT: &[(&str, u8)] = &[("sans-serif", FAM_ARIAL), ("serif", FAM_TIMES)];
    #[cfg(not(windows))]
    const PLAT: &[(&str, u8)] = &[
        ("sans-serif", FAM_SANS),
        ("serif", FAM_SERIF),
        ("helvetica neue", FAM_ARIAL),
        ("courier", FAM_MONO),
        ("menlo", FAM_MONO),
        ("noto sans", FAM_SANS),
        ("dejavu sans", FAM_SANS),
        ("ubuntu", FAM_SANS),
        ("cantarell", FAM_SANS),
        ("roboto", FAM_SANS),
        ("noto serif", FAM_SERIF),
        ("dejavu serif", FAM_SERIF),
        ("noto sans mono", FAM_MONO),
        ("noto mono", FAM_MONO),
        ("dejavu sans mono", FAM_MONO),
        ("liberation mono", FAM_MONO),
        ("cousine", FAM_MONO),
        ("ubuntu mono", FAM_MONO),
        ("liberation sans", FAM_ARIAL),
        ("arimo", FAM_ARIAL),
        ("nimbus sans", FAM_ARIAL),
        ("nimbus sans l", FAM_ARIAL),
        ("liberation serif", FAM_TIMES),
        ("tinos", FAM_TIMES),
        ("nimbus roman", FAM_TIMES),
    ];
    COMMON.iter().chain(PLAT).find(|(n, _)| *n == f).map(|(_, v)| *v)
}
pub(crate) fn set_family(st: &mut Style, v: &str) {
    let mut fam: i32 = -1;
    let mut fb: i32 = -1;
    let b = v.as_bytes();
    let n = b.len();
    let mut i = 0;
    while i < n {
        while i < n && (is_ws(b[i]) || b[i] == b',') {
            i += 1;
        }
        if i >= n {
            break;
        }
        let name: String;
        if b[i] == b'"' || b[i] == b'\'' {
            let q = b[i];
            i += 1;
            let s0 = i;
            while i < n && b[i] != q {
                i += 1;
            }
            name = sub(v, s0, i).to_lowercase();
            i += 1;
        } else {
            let s0 = i;
            while i < n && b[i] != b',' {
                i += 1;
            }
            name = sub(v, s0, i).trim_end().to_lowercase();
        }
        while i < n && b[i] != b',' {
            i += 1;
        }
        let name = crate::util::prefix_bytes(&name, 63);
        if name.is_empty() {
            continue;
        }
        let bi = builtin_family(name);
        if fam < 0 {
            let w = if bi.is_none() { crate::text::font::family_id(name) } else { -1 };
            if w >= 0 {
                fam = w;
            } else if let Some(bf) = bi {
                fam = bf as i32;
                fb = bf as i32;
                break;
            }
        } else if let Some(bf) = bi {
            fb = bf as i32;
            break;
        }
    }
    if fam < 0 {
        fam = FAM_DEFAULT as i32; // padrao dos navegadores
    }
    if fb < 0 {
        fb = if fam < FAM_BUILTIN as i32 { fam } else { FAM_DEFAULT as i32 };
    }
    st.fam = fam as u8;
    st.ffb = fb as u8;
    st.mono = fb == FAM_MONO as i32;
}
pub(crate) fn set_line_height(c: &mut Ctx, v: &str) {
    if ieq(v, "normal") {
        c.st.line_height = 0;
        return;
    }
    if ieq(v, "inherit") {
        c.st.line_height = c.parent.line_height;
        return;
    }
    let mut i = 0;
    if let Some(num) = parse_num(v.as_bytes(), &mut i) {
        if i == v.len() {
            c.st.line_height = -(num / 10); // fator x100
            return;
        }
    }
    if let Some(l) = parse_len(c, v) {
        if l.kind == L_VAL {
            let px = l.res(c.st.font_size);
            c.st.line_height = px.max(1);
        }
    }
}
fn set_font(c: &mut Ctx, v: &str) {
    let tok = split_tokens(v, 16);
    let k = tok.len();
    if k == 1 && (ieq(tok[0], "inherit") || ieq(tok[0], "initial")) {
        return;
    }
    c.st.bold = false;
    c.st.weight = 400;
    c.st.italic = false;
    c.st.line_height = 0;
    let mut i = 0;
    while i < k {
        let t = tok[i];
        let tb = t.as_bytes();
        if ieq(t, "italic") || ieq(t, "oblique") {
            c.st.italic = true;
        } else if ieq(t, "bold") || ieq(t, "bolder") || (tb.len() == 3 && (b'1'..=b'9').contains(&tb[0]) && &tb[1..] == b"00") {
            let par = c.parent;
            set_weight(c.st, t, par);
        } else if ieq(t, "normal") || ieq(t, "small-caps") {
        } else if tb[0].is_ascii_digit() || tb[0] == b'.' || font_kw(t, 16) > 0 || istarts(t, "calc") || istarts(t, "var") {
            if let Some(sl) = t.find('/') {
                set_font_size(c, &t[..sl]);
                set_line_height(c, &t[sl + 1..]);
            } else {
                set_font_size(c, t);
                if i + 1 < k && tok[i + 1].starts_with('/') {
                    if tok[i + 1].len() > 1 {
                        set_line_height(c, &tok[i + 1][1..]);
                    } else if i + 2 < k {
                        set_line_height(c, tok[i + 2]);
                        i += 1;
                    }
                    i += 1;
                }
            }
            // o resto e a familia
            if i + 1 < k {
                let off = tok[i + 1].as_ptr() as usize - v.as_ptr() as usize;
                set_family(c.st, &v[off..]);
            }
            break;
        }
        i += 1;
    }
}

// ---------------------------------------------------------------- bordas
fn border_width_kw(c: &Ctx, t: &str) -> Option<i32> {
    if ieq(t, "thin") {
        return Some(1);
    }
    if ieq(t, "medium") {
        return Some(3);
    }
    if ieq(t, "thick") {
        return Some(5);
    }
    match parse_len(c, t) {
        Some(l) if l.kind == L_VAL && l.pct == 0 => Some(l.px),
        _ => None,
    }
}
/// 0 nao e estilo; 1 com borda; 2 sem borda (none/hidden).
fn is_border_style(t: &str) -> u8 {
    const S: &[&str] = &["none", "hidden", "dotted", "dashed", "solid", "double", "groove", "ridge", "inset", "outset"];
    match S.iter().position(|s| ieq(t, s)) {
        Some(i) => 1 + (i < 2) as u8,
        None => 0,
    }
}
fn set_border(c: &mut Ctx, v: &str, mask: u8) {
    let (mut w, mut col, mut style) = (3, CUR_COLOR, 0);
    for t in split_tokens(v, 8) {
        let bs = is_border_style(t);
        if bs != 0 {
            style = bs;
            continue;
        }
        if let Some(ww) = border_width_kw(c, t) {
            w = ww;
            continue;
        }
        if let Some(cc) = parse_color(t) {
            col = cc;
        } else if ieq(t, "currentcolor") {
            col = CUR_COLOR;
        }
    }
    if style != 1 {
        w = 0;
    }
    for s in 0..4 {
        if mask & (1 << s) != 0 {
            c.st.border_w[s] = w;
            c.st.border_c[s] = col;
        }
    }
}

/// 1 a 4 valores -> top right bottom left
fn set_box4(c: &Ctx, v: &str) -> Option<[Len; 4]> {
    let tok = split_tokens(v, 4);
    let mut l = Vec::with_capacity(4);
    for t in &tok {
        l.push(parse_len(c, t)?);
    }
    Some(match l.len() {
        1 => [l[0]; 4],
        2 => [l[0], l[1], l[0], l[1]],
        3 => [l[0], l[1], l[2], l[1]],
        4 => [l[0], l[1], l[2], l[3]],
        _ => return None,
    })
}

pub fn display_of(v: &str) -> Option<u8> {
    const D: &[(&str, u8)] = &[
        ("none", D_NONE),
        ("inline", D_INLINE),
        ("block", D_BLOCK),
        ("inline-block", D_INLINE_BLOCK),
        ("list-item", D_LIST_ITEM),
        ("flex", D_FLEX),
        ("inline-flex", D_INLINE_FLEX),
        ("grid", D_GRID),
        ("inline-grid", D_INLINE_GRID),
        ("table", D_TABLE),
        ("inline-table", D_INLINE_TABLE),
        ("table-row-group", D_ROW_GROUP),
        ("table-header-group", D_ROW_GROUP),
        ("table-footer-group", D_ROW_GROUP),
        ("table-row", D_ROW),
        ("table-cell", D_CELL),
        ("table-caption", D_CAPTION),
        ("contents", D_CONTENTS),
        ("flow-root", D_BLOCK),
        ("table-column", D_NONE),
        ("table-column-group", D_NONE),
        ("-webkit-box", D_FLEX),
        ("-webkit-inline-box", D_INLINE_FLEX),
        ("-webkit-flex", D_FLEX),
        ("-ms-flexbox", D_FLEX),
        ("run-in", D_BLOCK),
        ("block flex", D_FLEX),
        ("inline flex", D_INLINE_FLEX),
        ("block flow", D_BLOCK),
        ("ruby", D_INLINE),
        ("block grid", D_GRID),
        ("inline grid", D_INLINE_GRID),
        ("block flow-root", D_BLOCK),
        ("inline flow-root", D_INLINE_BLOCK),
    ];
    D.iter().find(|(k, _)| ieq(v, k)).map(|(_, d)| *d)
}

// ------------------------------------------------- fundo e mascara
/// url(...) -> URL absoluta (relativa a folha de estilo, nao a pagina).
fn css_url(c: &Ctx, v: &str) -> Option<Str> {
    let u = v.find("url(")?;
    let b = v.as_bytes();
    let mut k = u + 4;
    while k < b.len() && b[k] == b' ' {
        k += 1;
    }
    let q = if k < b.len() && (b[k] == b'"' || b[k] == b'\'') {
        k += 1;
        b[k - 1]
    } else {
        0
    };
    let s0 = k;
    while k < b.len() && (if q != 0 { b[k] != q } else { b[k] != b')' }) {
        k += 1;
    }
    let mut e = k;
    while q == 0 && e > s0 && b[e - 1] == b' ' {
        e -= 1;
    }
    let rel = sub(v, s0, e);
    if rel.len() >= 5 && istarts(rel, "data:") {
        return Some(Rc::from(rel));
    }
    if rel.len() >= crate::url::URLMAX {
        return None;
    }
    let base = c.base.as_deref().unwrap_or(&c.doc.url);
    crate::url::resolve(base, rel).map(|s| Rc::from(s.as_str()))
}
/// (deslocamento, eixo): eixo 1 horizontal, 2 vertical, 0 centro.
fn pos_kw(t: &str) -> Option<(Len, u8)> {
    let mut p = Len::px(0);

    let axis = if ieq(t, "left") {
        1
    } else if ieq(t, "right") {
        p.pct = 10000;
        1
    } else if ieq(t, "top") {
        2
    } else if ieq(t, "bottom") {
        p.pct = 10000;
        2
    } else if ieq(t, "center") {
        p.pct = 5000;
        0
    } else {
        return None;
    };
    Some((p, axis))
}
fn set_pos(c: &Ctx, tok: &[&str]) -> Option<(Len, Len)> {
    let k = tok.len();
    let mut v: Vec<(Len, u8)> = Vec::new();
    let mut i = 0;
    while i < k && v.len() < 2 {
        if let Some((mut l, a)) = pos_kw(tok[i]) {
            if k >= 3 && a != 0 && i + 1 < k {
                if let Some(off) = parse_len(c, tok[i + 1]).filter(|o| o.kind == L_VAL) {
                    if l.pct != 0 {
                        l.px -= off.px;
                        l.pct -= off.pct;
                    } else {
                        l.px += off.px;
                        l.pct += off.pct;
                    }
                    i += 1;
                }
            }
            v.push((l, a));
        } else if let Some(l) = parse_len(c, tok[i]).filter(|l| l.kind == L_VAL) {
            v.push((l, 0));
        }
        i += 1;
    }
    let half = Len { px: 0, pct: 5000, kind: L_VAL, lim: 0 };
    match v.len() {
        0 => None,
        1 => {
            if v[0].1 == 2 {
                Some((half, v[0].0))
            } else {
                Some((v[0].0, half))
            }
        }
        _ => {
            if v[0].1 == 2 || v[1].1 == 1 {
                Some((v[1].0, v[0].0))
            } else {
                Some((v[0].0, v[1].0))
            }
        }
    }
}
fn set_size(c: &Ctx, tok: &[&str]) -> Option<(u8, Len, Len)> {
    if tok.is_empty() {
        return None;
    }
    if ieq(tok[0], "cover") {
        return Some((1, Len::AUTO, Len::AUTO));
    }
    if ieq(tok[0], "contain") {
        return Some((2, Len::AUTO, Len::AUTO));
    }
    let mut a = Len::AUTO;
    let mut b = Len::AUTO;
    if !ieq(tok[0], "auto") {
        a = parse_len(c, tok[0]).unwrap_or(Len::AUTO);
    }
    if tok.len() > 1 && !ieq(tok[1], "auto") {
        b = parse_len(c, tok[1]).unwrap_or(Len::AUTO);
    }
    let kind = if a.kind == L_VAL || b.kind == L_VAL { 3 } else { 0 };
    Some((kind, a, b))
}
fn set_repeat(t: &str) -> Option<u8> {
    if ieq(t, "no-repeat") {
        Some(0)
    } else if ieq(t, "repeat-x") {
        Some(1)
    } else if ieq(t, "repeat-y") {
        Some(2)
    } else if ieq(t, "repeat") || ieq(t, "space") || ieq(t, "round") {
        Some(3)
    } else {
        None
    }
}
/// Atalho background/mask: cor, url, repeticao, posicao [/ tamanho].
fn set_layer(c: &mut Ctx, v: &str, mask: bool) {
    let tok = split_tokens(v, 16);
    let mut pt: Vec<&str> = Vec::new();
    let mut zt: Vec<&str> = Vec::new();
    let mut after_slash = false;
    for t in tok {
        if istarts(t, "url(") {
            let u = css_url(c, t);
            if mask {
                c.st.mask_url = u;
            } else {
                c.st.bg_url = u;
            }
            continue;
        }
        if let Some(r) = set_repeat(t) {
            if mask {
                c.st.mask_rep = r;
            } else {
                c.st.bg_rep = r;
            }
            continue;
        }
        if let Some(sl) = t.find('/') {
            if sl > 0 && pt.len() < 4 {
                pt.push(&t[..sl]);
            }
            after_slash = true;
            if sl + 1 < t.len() && zt.len() < 2 {
                zt.push(&t[sl + 1..]);
            }
            continue;
        }
        let tb = t.as_bytes();
        let is_pos = pos_kw(t).is_some() || tb[0].is_ascii_digit() || tb[0] == b'-' || tb[0] == b'.' || istarts(t, "calc(");
        if after_slash {
            if zt.len() < 2 && (is_pos || ieq(t, "auto") || ieq(t, "cover") || ieq(t, "contain")) {
                zt.push(t);
            }
            continue;
        }
        if is_pos && pt.len() < 4 {
            pt.push(t);
        }
    }
    if !pt.is_empty() {
        if let Some((x, y)) = set_pos(c, &pt) {
            if mask {
                c.st.mask_px = x;
                c.st.mask_py = y;
            } else {
                c.st.bg_px = x;
                c.st.bg_py = y;
            }
        }
    }
    if !zt.is_empty() {
        if let Some((k, w, h)) = set_size(c, &zt) {
            if mask {
                c.st.mask_szk = k;
                c.st.mask_sw = w;
                c.st.mask_sh = h;
            } else {
                c.st.bg_szk = k;
                c.st.bg_sw = w;
                c.st.bg_sh = h;
            }
        }
    }
}

fn is_global_kw(v: &str) -> bool {
    ieq(v, "inherit") || ieq(v, "initial") || ieq(v, "unset") || ieq(v, "revert") || ieq(v, "revert-layer")
}

/// content: de ::before/::after -> texto (None = none/normal: sem caixa).
fn parse_content(c: &Ctx, v: &str) -> Option<Str> {
    if ieq(v, "none") || ieq(v, "normal") {
        return None;
    }
    let mut b = String::new();
    let s = v.as_bytes();
    let n = s.len();
    let mut i = 0;
    while i < n {
        let ch = s[i];
        if is_ws(ch) {
            i += 1;
            continue;
        }
        if ch == b'/' {
            break; // texto alternativo
        }
        if ch == b'"' || ch == b'\'' {
            i += 1;
            let mut seg: Vec<u8> = Vec::new();
            while i < n && s[i] != ch {
                if s[i] == b'\\' && i + 1 < n {
                    i += 1;
                    let mut cp: u32 = 0;
                    let mut hn = 0;
                    while hn < 6 && i < n {
                        let h = s[i].to_ascii_lowercase();
                        if h.is_ascii_digit() {
                            cp = cp * 16 + (h - b'0') as u32;
                        } else if (b'a'..=b'f').contains(&h) {
                            cp = cp * 16 + (h - b'a' + 10) as u32;
                        } else {
                            break;
                        }
                        hn += 1;
                        i += 1;
                    }
                    if hn > 0 {
                        if i < n && s[i] == b' ' {
                            i += 1;
                        }
                        if cp == 0xA {
                            cp = b' ' as u32;
                        }
                        // area de uso privado: icones de fontes que nao temos
                        if cp != 0 && !(0xE000..=0xF8FF).contains(&cp) && cp < 0xF0000 {
                            let mut t = String::new();
                            push_cp(&mut t, cp);
                            seg.extend_from_slice(t.as_bytes());
                        }
                    } else if s[i] != b'\n' {
                        seg.push(s[i]);
                        i += 1;
                    }
                    continue;
                }
                seg.push(s[i]);
                i += 1;
            }
            b.push_str(&String::from_utf8_lossy(&seg));
            i += 1;
            continue;
        }
        let mut j = i;
        while j < n && !is_ws(s[j]) && s[j] != b'(' {
            j += 1;
        }
        let w = sub(v, i, j);
        if j < n && s[j] == b'(' {
            let mut depth = 0;
            let mut k = j;
            while k < n {
                if s[k] == b'(' {
                    depth += 1;
                } else if s[k] == b')' {
                    depth -= 1;
                    if depth == 0 {
                        k += 1;
                        break;
                    }
                }
                k += 1;
            }
            if w.eq_ignore_ascii_case("attr") {
                let inner = sub(v, j + 1, k.saturating_sub(1).max(j + 1)).trim();
                let name: String =
                    inner.split(|ch: char| ch == ',' || ch.is_whitespace() || ch == ')').next().unwrap_or("").to_ascii_lowercase();
                if let Some(av) = c.doc.attr(c.el, &name) {
                    b.push_str(av);
                }
            }
            i = k;
            continue;
        }
        if ieq(w, "open-quote") {
            b.push('\u{201C}');
        } else if ieq(w, "close-quote") {
            b.push('\u{201D}');
        }
        i = j;
    }
    Some(Rc::from(b.as_str()))
}

fn rc(s: &str) -> Option<Str> {
    Some(Rc::from(s))
}

fn align_kw(v: &str) -> u8 {
    if istarts(v, "center") {
        AI_CENTER
    } else if istarts(v, "flex-start") || istarts(v, "start") || istarts(v, "self-start") {
        AI_START
    } else if istarts(v, "flex-end") || istarts(v, "end") || istarts(v, "self-end") {
        AI_END
    } else if istarts(v, "baseline") {
        AI_BASELINE
    } else if istarts(v, "auto") {
        255
    } else {
        AI_STRETCH
    }
}

/// Aplica uma propriedade (valor ja sem var()).
pub(crate) fn apply_decl(c: &mut Ctx, prop: P, v: &str) {
    let v = v.trim();
    if v.is_empty() {
        return;
    }
    let par = c.parent;
    if prop == P::ALL {
        if !is_global_kw(v) {
            return;
        }
        let keep = c.st.vars.take();
        *c.st = Style::initial();
        c.st.vars = keep;
        if !ieq(v, "initial") {
            let st = &mut *c.st;
            st.color = par.color;
            st.font_size = par.font_size;
            st.bold = par.bold;
            st.weight = par.weight;
            st.italic = par.italic;
            st.mono = par.mono;
            st.fam = par.fam;
            st.ffb = par.ffb;
            st.text_align = par.text_align;
            st.wk_center = par.wk_center;
            st.white_space = par.white_space;
            st.line_height = par.line_height;
            st.visibility = par.visibility;
            st.list_style = par.list_style;
            st.letter_spacing = par.letter_spacing;
            st.cursor_pointer = par.cursor_pointer;
            st.upper = par.upper;
            st.lower = par.lower;
            st.capitalize = par.capitalize;
        }
        return;
    }
    if is_global_kw(v) {
        // unset/revert: herda nas propriedades herdadas, volta ao inicial nas outras
        let inherited = matches!(
            prop,
            P::COLOR
                | P::FONT_SIZE
                | P::FONT_WEIGHT
                | P::FONT_STYLE
                | P::FONT_FAMILY
                | P::TEXT_ALIGN
                | P::WHITE_SPACE
                | P::VISIBILITY
                | P::LINE_HEIGHT
                | P::LETTER_SPACING
                | P::TEXT_TRANSFORM
                | P::TEXT_INDENT
                | P::WORD_BREAK
                | P::OVERFLOW_WRAP
                | P::WORD_WRAP
                | P::LIST_STYLE
                | P::LIST_STYLE_TYPE
                | P::CURSOR
        );
        let inh = ieq(v, "inherit") || (inherited && !ieq(v, "initial"));
        let ini = Style::initial();
        let src: &Style = if inh { par } else { &ini };
        let st = &mut *c.st;
        match prop {
            P::COLOR => st.color = src.color,
            P::BACKGROUND | P::BACKGROUND_COLOR => st.bg = if inh { par.bg } else { 0 },
            P::DISPLAY => st.display = if inh { par.display } else { D_INLINE },
            P::FONT_WEIGHT => {
                st.bold = src.bold;
                st.weight = src.weight;
            }
            P::FONT_STYLE => st.italic = src.italic,
            P::TEXT_ALIGN => {
                st.text_align = src.text_align;
                st.wk_center = src.wk_center;
            }
            P::WHITE_SPACE => st.white_space = src.white_space,
            P::VISIBILITY => st.visibility = src.visibility,
            P::WIDTH => st.width = src.width,
            P::HEIGHT => st.height = src.height,
            P::MARGIN => st.margin = src.margin,
            P::PADDING => st.padding = src.padding,
            P::TEXT_DECORATION | P::TEXT_DECORATION_LINE => {
                st.underline = src.underline;
                st.strike = src.strike;
            }
            P::BORDER => {
                st.border_w = src.border_w;
                st.border_c = src.border_c;
            }
            P::POSITION => st.position = src.position,
            P::FLOAT => st.floating = src.floating,
            P::LINE_HEIGHT => st.line_height = src.line_height,
            P::FONT_FAMILY => {
                st.mono = src.mono;
                st.fam = src.fam;
                st.ffb = src.ffb;
            }
            P::FONT_SIZE => st.font_size = src.font_size,
            P::BOX_SIZING => st.box_border = src.box_border,
            P::LETTER_SPACING => st.letter_spacing = src.letter_spacing,
            P::TEXT_TRANSFORM => {
                st.upper = src.upper;
                st.lower = src.lower;
                st.capitalize = src.capitalize;
            }
            P::TEXT_INDENT => st.indent = src.indent,
            P::WORD_BREAK | P::OVERFLOW_WRAP | P::WORD_WRAP => st.break_words = src.break_words,
            P::LIST_STYLE | P::LIST_STYLE_TYPE => st.list_style = src.list_style,
            P::CURSOR => st.cursor_pointer = src.cursor_pointer,
            P::VERTICAL_ALIGN => st.valign = src.valign,
            P::OVERFLOW | P::OVERFLOW_X | P::OVERFLOW_Y => st.overflow_hidden = src.overflow_hidden,
            P::OPACITY => st.opacity = src.opacity,
            P::Z_INDEX => st.z_index = src.z_index,
            P::MIN_WIDTH => st.min_w = src.min_w,
            P::MAX_WIDTH => st.max_w = src.max_w,
            P::MIN_HEIGHT => st.min_h = src.min_h,
            P::MAX_HEIGHT => st.max_h = src.max_h,
            P::MARGIN_TOP => st.margin[0] = src.margin[0],
            P::MARGIN_RIGHT => st.margin[1] = src.margin[1],
            P::MARGIN_BOTTOM => st.margin[2] = src.margin[2],
            P::MARGIN_LEFT => st.margin[3] = src.margin[3],
            P::PADDING_TOP => st.padding[0] = src.padding[0],
            P::PADDING_RIGHT => st.padding[1] = src.padding[1],
            P::PADDING_BOTTOM => st.padding[2] = src.padding[2],
            P::PADDING_LEFT => st.padding[3] = src.padding[3],
            P::TOP => st.inset[0] = src.inset[0],
            P::RIGHT => st.inset[1] = src.inset[1],
            P::BOTTOM => st.inset[2] = src.inset[2],
            P::LEFT => st.inset[3] = src.inset[3],
            P::INSET => st.inset = src.inset,
            P::BORDER_RADIUS => st.radius = src.radius,
            P::FLEX_GROW => st.flex_grow = src.flex_grow,
            P::FLEX_SHRINK => st.flex_shrink = src.flex_shrink,
            P::FLEX_BASIS => st.flex_basis = src.flex_basis,
            P::FLEX => {
                st.flex_grow = src.flex_grow;
                st.flex_shrink = src.flex_shrink;
                st.flex_basis = src.flex_basis;
            }
            P::FLEX_DIRECTION => st.flex_dir_col = src.flex_dir_col,
            P::FLEX_WRAP => st.flex_wrap = src.flex_wrap,
            P::JUSTIFY_CONTENT => st.justify = src.justify,
            P::ORDER => st.order = src.order,
            P::CLEAR => st.clear = src.clear,
            P::TEXT_OVERFLOW => st.ellipsis = src.ellipsis,
            _ => {}
        }
        return;
    }
    match prop {
        P::DISPLAY => {
            if let Some(d) = display_of(v) {
                c.st.display = d;
                let wk = ieq(v, "-webkit-box") || ieq(v, "-webkit-inline-box");
                c.st.flow_root = (c.st.flow_root & !(1 | 4)) | ieq(v, "flow-root") as u8 | if wk { 4 } else { 0 };
            }
        }
        P::CLEAR => {
            c.st.clear = if ieq(v, "left") || ieq(v, "inline-start") {
                1
            } else if ieq(v, "right") || ieq(v, "inline-end") {
                2
            } else if ieq(v, "both") {
                3
            } else {
                0
            }
        }
        P::CONTENT => c.st.content = parse_content(c, v),
        P::POSITION => {
            c.st.position = if ieq(v, "static") {
                POS_STATIC
            } else if ieq(v, "relative") {
                POS_RELATIVE
            } else if ieq(v, "absolute") {
                POS_ABSOLUTE
            } else if ieq(v, "fixed") {
                POS_FIXED
            } else if ieq(v, "sticky") || ieq(v, "-webkit-sticky") {
                POS_STICKY
            } else {
                c.st.position
            }
        }
        P::FLOAT => {
            c.st.floating = if ieq(v, "left") || ieq(v, "inline-start") {
                1
            } else if ieq(v, "right") || ieq(v, "inline-end") {
                2
            } else {
                0
            }
        }
        P::COLOR => {
            if let Some(col) = parse_color(v) {
                c.st.color = col;
            } else if ieq(v, "currentcolor") {
                c.st.color = par.color;
            }
        }
        P::BACKGROUND_COLOR => {
            if let Some(col) = parse_color(v) {
                c.st.bg = col;
            } else if ieq(v, "currentcolor") {
                c.st.bg = c.st.color;
            }
        }
        P::BACKGROUND => {
            // o atalho redefine tudo: cor transparente e sem imagem, salvo o que vier
            c.st.bg = 0;
            c.st.bg_url = None;
            c.st.bg_grad = None;
            c.st.bg_rep = 3;
            c.st.bg_szk = 0;
            c.st.bg_px = Len::px(0);
            c.st.bg_py = Len::px(0);
            if ieq(v, "none") {
                return;
            }
            set_layer(c, v, false);
            for t in split_tokens(v, 8) {
                if let Some(col) = parse_color(t) {
                    c.st.bg = col;
                } else if istarts(t, "url(") {
                } else if (istarts(t, "linear-gradient")
                    || istarts(t, "radial-gradient")
                    || istarts(t, "repeating-")
                    || istarts(t, "conic-gradient"))
                    && c.st.bg_grad.is_none()
                {
                    c.st.bg_grad = rc(t);
                }
            }
        }
        P::BACKGROUND_IMAGE => {
            c.st.bg_url = None;
            c.st.bg_grad = None;
            if istarts(v, "url(") {
                c.st.bg_url = css_url(c, v);
            } else if istarts(v, "linear-gradient")
                || istarts(v, "radial-gradient")
                || istarts(v, "repeating-")
                || istarts(v, "conic-gradient")
            {
                c.st.bg_grad = split_tokens(v, 8).first().and_then(|t| rc(t));
            }
        }
        P::FONT_SIZE => {} // aplicado antes
        P::FONT_WEIGHT => set_weight(c.st, v, par),
        P::FONT_STYLE => c.st.italic = ieq(v, "italic") || ieq(v, "oblique") || istarts(v, "oblique"),
        P::FONT_FAMILY => set_family(c.st, v),
        P::FONT => set_font(c, v),
        P::LINE_HEIGHT => set_line_height(c, v),
        P::TEXT_ALIGN => {
            c.st.wk_center = ieq(v, "-webkit-center") || ieq(v, "-moz-center");
            c.st.text_align = if ieq(v, "center") || ieq(v, "-webkit-center") || ieq(v, "-moz-center") {
                TA_CENTER
            } else if ieq(v, "right") || ieq(v, "end") || ieq(v, "-webkit-right") {
                TA_RIGHT
            } else if ieq(v, "justify") {
                TA_JUSTIFY
            } else {
                TA_LEFT
            }
        }
        P::TEXT_DECORATION | P::TEXT_DECORATION_LINE => {
            c.st.underline = icontains(v, "underline");
            c.st.strike = icontains(v, "line-through");
        }
        P::TEXT_TRANSFORM => {
            c.st.upper = ieq(v, "uppercase");
            c.st.lower = ieq(v, "lowercase");
            c.st.capitalize = ieq(v, "capitalize");
        }
        P::TEXT_INDENT => {
            if let Some(l) = parse_len(c, v).filter(|l| l.kind == L_VAL) {
                c.st.indent = l.px;
            }
        }
        P::LETTER_SPACING => c.st.letter_spacing = letter_spacing64(c, v),
        P::TEXT_OVERFLOW => c.st.ellipsis = ieq(v, "ellipsis"),
        P::WHITE_SPACE => {
            c.st.white_space = if ieq(v, "nowrap") {
                WS_NOWRAP
            } else if ieq(v, "pre") {
                WS_PRE
            } else if ieq(v, "pre-wrap") || ieq(v, "break-spaces") {
                WS_PRE_WRAP
            } else if ieq(v, "pre-line") {
                WS_PRE_LINE
            } else {
                WS_NORMAL
            }
        }
        P::WORD_BREAK | P::OVERFLOW_WRAP | P::WORD_WRAP => {
            c.st.break_words = ieq(v, "break-all") || ieq(v, "break-word") || ieq(v, "anywhere")
        }
        P::VISIBILITY => c.st.visibility = !(ieq(v, "hidden") || ieq(v, "collapse")),
        P::LIST_STYLE | P::LIST_STYLE_TYPE => {
            for t in split_tokens(v, 4) {
                if ieq(t, "none") {
                    c.st.list_style = LS_NONE;
                } else if ieq(t, "disc") {
                    c.st.list_style = LS_DISC;
                } else if ieq(t, "circle") {
                    c.st.list_style = LS_CIRCLE;
                } else if ieq(t, "square") {
                    c.st.list_style = LS_SQUARE;
                } else if ieq(t, "decimal") || ieq(t, "decimal-leading-zero") {
                    c.st.list_style = LS_DECIMAL;
                } else if istarts(t, "lower-alpha") || istarts(t, "upper-alpha") || istarts(t, "lower-latin") || istarts(t, "upper-latin") {
                    c.st.list_style = LS_ALPHA;
                } else if istarts(t, "lower-roman") || istarts(t, "upper-roman") {
                    c.st.list_style = LS_ROMAN;
                }
            }
        }
        P::MARGIN => {
            if let Some(b) = set_box4(c, v) {
                c.st.margin = b;
            }
        }
        P::MARGIN_TOP | P::MARGIN_BLOCK_START => side(c, v, |s| &mut s.margin[0]),
        P::MARGIN_RIGHT | P::MARGIN_INLINE_END => side(c, v, |s| &mut s.margin[1]),
        P::MARGIN_BOTTOM | P::MARGIN_BLOCK_END => side(c, v, |s| &mut s.margin[2]),
        P::MARGIN_LEFT | P::MARGIN_INLINE_START => side(c, v, |s| &mut s.margin[3]),
        P::MARGIN_INLINE => pair(c, v, |s| &mut s.margin, 3, 1),
        P::MARGIN_BLOCK => pair(c, v, |s| &mut s.margin, 0, 2),
        P::PADDING => {
            if let Some(b) = set_box4(c, v) {
                c.st.padding = b;
            }
        }
        P::PADDING_TOP | P::PADDING_BLOCK_START => side(c, v, |s| &mut s.padding[0]),
        P::PADDING_RIGHT | P::PADDING_INLINE_END => side(c, v, |s| &mut s.padding[1]),
        P::PADDING_BOTTOM | P::PADDING_BLOCK_END => side(c, v, |s| &mut s.padding[2]),
        P::PADDING_LEFT | P::PADDING_INLINE_START => side(c, v, |s| &mut s.padding[3]),
        P::PADDING_INLINE => pair(c, v, |s| &mut s.padding, 3, 1),
        P::PADDING_BLOCK => pair(c, v, |s| &mut s.padding, 0, 2),
        P::BORDER => set_border(c, v, 15),
        P::BORDER_TOP => set_border(c, v, 1),
        P::BORDER_RIGHT => set_border(c, v, 2),
        P::BORDER_BOTTOM => set_border(c, v, 4),
        P::BORDER_LEFT => set_border(c, v, 8),
        P::BORDER_WIDTH => {
            let tok = split_tokens(v, 4);
            let mut w = [0i32; 4];
            for (i, t) in tok.iter().enumerate() {
                match border_width_kw(c, t) {
                    Some(x) => w[i] = x,
                    None => return,
                }
            }
            match tok.len() {
                1 => w = [w[0]; 4],
                2 => {
                    w[2] = w[0];
                    w[3] = w[1];
                }
                3 => w[3] = w[1],
                _ => {}
            }
            if !tok.is_empty() {
                for s in 0..4 {
                    if c.st.border_w[s] != 0 || c.st.border_c[s] != 0 {
                        c.st.border_w[s] = w[s];
                    }
                }
            }
        }
        P::BORDER_TOP_WIDTH | P::BORDER_RIGHT_WIDTH | P::BORDER_BOTTOM_WIDTH | P::BORDER_LEFT_WIDTH => {
            let s = match prop {
                P::BORDER_TOP_WIDTH => 0,
                P::BORDER_RIGHT_WIDTH => 1,
                P::BORDER_BOTTOM_WIDTH => 2,
                _ => 3,
            };
            if let Some(w) = border_width_kw(c, v) {
                if c.st.border_w[s] != 0 || c.st.border_c[s] != 0 {
                    c.st.border_w[s] = w;
                }
            }
        }
        P::BORDER_COLOR => {
            let tok = split_tokens(v, 4);
            let mut cc = [0u32; 4];
            for (i, t) in tok.iter().enumerate() {
                match parse_color(t) {
                    Some(x) => cc[i] = x,
                    None => return,
                }
            }
            match tok.len() {
                1 => cc = [cc[0]; 4],
                2 => {
                    cc[2] = cc[0];
                    cc[3] = cc[1];
                }
                3 => cc[3] = cc[1],
                _ => {}
            }
            if !tok.is_empty() {
                c.st.border_c = cc;
            }
        }
        P::BORDER_TOP_COLOR | P::BORDER_RIGHT_COLOR | P::BORDER_BOTTOM_COLOR | P::BORDER_LEFT_COLOR => {
            let s = match prop {
                P::BORDER_TOP_COLOR => 0,
                P::BORDER_RIGHT_COLOR => 1,
                P::BORDER_BOTTOM_COLOR => 2,
                _ => 3,
            };
            if let Some(col) = parse_color(v) {
                c.st.border_c[s] = col;
            }
        }
        P::BORDER_STYLE => {
            let tok = split_tokens(v, 4);
            let mut bs = [0u8; 4];
            for (i, t) in tok.iter().enumerate() {
                bs[i] = is_border_style(t);
            }
            match tok.len() {
                1 => bs = [bs[0]; 4],
                2 => {
                    bs[2] = bs[0];
                    bs[3] = bs[1];
                }
                3 => bs[3] = bs[1],
                _ => {}
            }
            if !tok.is_empty() {
                for s in 0..4 {
                    if bs[s] == 2 {
                        c.st.border_w[s] = 0;
                    } else if bs[s] == 1 && c.st.border_w[s] == 0 {
                        c.st.border_w[s] = 3;
                    }
                }
            }
        }
        P::BORDER_TOP_STYLE | P::BORDER_RIGHT_STYLE | P::BORDER_BOTTOM_STYLE | P::BORDER_LEFT_STYLE => {
            let s = match prop {
                P::BORDER_TOP_STYLE => 0,
                P::BORDER_RIGHT_STYLE => 1,
                P::BORDER_BOTTOM_STYLE => 2,
                _ => 3,
            };
            let bs = is_border_style(v);
            if bs == 2 {
                c.st.border_w[s] = 0;
            } else if bs == 1 && c.st.border_w[s] == 0 {
                c.st.border_w[s] = 3;
            }
        }
        P::BORDER_RADIUS => {
            if let Some(l) = parse_len_prefix(c, v).filter(|l| l.kind == L_VAL) {
                c.st.radius = if l.pct != 0 { 999 } else { l.px };
            }
        }
        P::BORDER_SPACING => {
            if let Some(l) = parse_len_prefix(c, v).filter(|l| l.kind == L_VAL) {
                c.st.gap_col = l;
            }
        }
        P::WIDTH => match content_kw(v) {
            Some(k) => c.st.width = Len { kind: k, ..Len::AUTO },
            None => side(c, v, |s| &mut s.width),
        },
        // nas demais, as palavras de conteudo ficam como auto/none (validas: apagam o valor anterior)
        P::HEIGHT => match content_kw(v) {
            Some(_) => c.st.height = Len::AUTO,
            None => side(c, v, |s| &mut s.height),
        },
        P::MIN_WIDTH => match content_kw(v) {
            Some(_) => c.st.min_w = Len::AUTO,
            None => side(c, v, |s| &mut s.min_w),
        },
        P::MAX_WIDTH => match content_kw(v) {
            Some(_) => c.st.max_w = Len::NONE,
            None => side(c, v, |s| &mut s.max_w),
        },
        P::MIN_HEIGHT => match content_kw(v) {
            Some(_) => c.st.min_h = Len::AUTO,
            None => side(c, v, |s| &mut s.min_h),
        },
        P::MAX_HEIGHT => match content_kw(v) {
            Some(_) => c.st.max_h = Len::NONE,
            None => side(c, v, |s| &mut s.max_h),
        },
        P::TOP => side(c, v, |s| &mut s.inset[0]),
        P::RIGHT => side(c, v, |s| &mut s.inset[1]),
        P::BOTTOM => side(c, v, |s| &mut s.inset[2]),
        P::LEFT => side(c, v, |s| &mut s.inset[3]),
        P::INSET => {
            if let Some(b) = set_box4(c, v) {
                c.st.inset = b;
            }
        }
        P::OVERFLOW | P::OVERFLOW_X | P::OVERFLOW_Y => {
            let hid = istarts(v, "hidden") || istarts(v, "clip");
            if prop != P::OVERFLOW_X {
                c.st.overflow_hidden = hid;
            }
            if hid {
                c.st.overflow_hidden = true;
            }
            // hidden/auto/scroll criam um contexto proprio para floats (clip nao)
            if istarts(v, "hidden") || istarts(v, "auto") || istarts(v, "scroll") || istarts(v, "overlay") {
                c.st.flow_root |= 2;
            } else if prop == P::OVERFLOW {
                c.st.flow_root &= !2;
            }
        }
        P::BOX_SIZING => c.st.box_border = ieq(v, "border-box"),
        P::BOX_ORIENT => {
            let vert = ieq(v, "vertical") || ieq(v, "block-axis");
            c.st.flow_root = (c.st.flow_root & !8) | if vert { 8 } else { 0 };
        }
        P::WEBKIT_LINE_CLAMP | P::LINE_CLAMP => {
            let mut i = 0;
            c.st.line_clamp = parse_num(v.as_bytes(), &mut i).map(|n| (n / 1000).clamp(0, 255) as u8).unwrap_or(0);
        }
        P::FLEX_DIRECTION => c.st.flex_dir_col = istarts(v, "column"),
        P::FLEX_WRAP => c.st.flex_wrap = ieq(v, "wrap") || ieq(v, "wrap-reverse"),
        P::FLEX_FLOW => {
            for t in split_tokens(v, 2) {
                if istarts(t, "column") {
                    c.st.flex_dir_col = true;
                } else if istarts(t, "row") {
                    c.st.flex_dir_col = false;
                } else if istarts(t, "wrap") {
                    c.st.flex_wrap = true;
                } else if ieq(t, "nowrap") {
                    c.st.flex_wrap = false;
                }
            }
        }
        P::FLEX => {
            if ieq(v, "none") {
                c.st.flex_grow = 0;
                c.st.flex_shrink = 0;
                c.st.flex_basis = Len::AUTO;
                return;
            }
            if ieq(v, "auto") {
                c.st.flex_grow = 100;
                c.st.flex_shrink = 100;
                c.st.flex_basis = Len::AUTO;
                return;
            }
            let mut nums = 0;
            c.st.flex_basis = Len::px(0);
            c.st.flex_shrink = 100;
            for t in split_tokens(v, 3) {
                let mut j = 0;
                match parse_num(t.as_bytes(), &mut j) {
                    Some(num) if j == t.len() => {
                        if nums == 0 {
                            c.st.flex_grow = num / 10;
                        } else {
                            c.st.flex_shrink = num / 10;
                        }
                        nums += 1;
                    }
                    _ => {
                        if let Some(l) = parse_len(c, t) {
                            c.st.flex_basis = l;
                        } else if ieq(t, "content") {
                            c.st.flex_basis = Len::AUTO;
                        }
                    }
                }
            }
        }
        P::FLEX_GROW => {
            let mut j = 0;
            if let Some(num) = parse_num(v.as_bytes(), &mut j) {
                c.st.flex_grow = num / 10;
            }
        }
        P::FLEX_SHRINK => {
            let mut j = 0;
            if let Some(num) = parse_num(v.as_bytes(), &mut j) {
                c.st.flex_shrink = num / 10;
            }
        }
        P::FLEX_BASIS => {
            if let Some(l) = parse_len(c, v) {
                c.st.flex_basis = l;
            } else if ieq(v, "content") {
                c.st.flex_basis = Len::AUTO;
            }
        }
        P::JUSTIFY_CONTENT | P::PLACE_CONTENT => {
            let w = if prop == P::PLACE_CONTENT { v.split_whitespace().last().unwrap_or(v) } else { v };
            c.st.justify = if istarts(w, "center") {
                JC_CENTER
            } else if istarts(w, "flex-end") || istarts(w, "end") || istarts(w, "right") {
                JC_END
            } else if istarts(w, "space-between") {
                JC_BETWEEN
            } else if istarts(w, "space-around") {
                JC_AROUND
            } else if istarts(w, "space-evenly") {
                JC_EVENLY
            } else {
                JC_START
            }
        }
        P::ALIGN_ITEMS | P::ALIGN_SELF | P::PLACE_ITEMS => {
            let a = align_kw(v);
            if prop == P::ALIGN_SELF {
                c.st.align_self = a;
            } else {
                c.st.align_items = if a == 255 { AI_STRETCH } else { a };
            }
            if prop == P::PLACE_ITEMS {
                let w = match v.find(' ') {
                    Some(sp) => &v[sp + 1..],
                    None => v,
                };
                c.st.justify_items = if istarts(w, "center") {
                    AI_CENTER
                } else if istarts(w, "start") || istarts(w, "flex-start") {
                    AI_START
                } else if istarts(w, "end") || istarts(w, "flex-end") {
                    AI_END
                } else {
                    AI_STRETCH
                };
            }
        }
        P::GAP => {
            let tok = split_tokens(v, 2);
            if let Some(l) = tok.first().and_then(|t| parse_len(c, t)) {
                c.st.gap_row = l;
                c.st.gap_col = l;
            }
            if tok.len() == 2 {
                if let Some(l) = parse_len(c, tok[1]) {
                    c.st.gap_col = l;
                }
            }
        }
        P::ROW_GAP => side(c, v, |s| &mut s.gap_row),
        P::COLUMN_GAP => side(c, v, |s| &mut s.gap_col),
        P::ASPECT_RATIO => {
            // "16 / 9", "1.5", "auto 4 / 3"
            let p = if istarts(v, "auto") { &v[4..] } else { v };
            let p = p.trim_start();
            let (a, used) = crate::util::strtod(p);
            let rest = p[used..].trim_start();
            let b = if let Some(r) = rest.strip_prefix('/') { crate::util::strtod(r).0 } else { 1.0 };
            c.st.aspect = if a > 0.0 && b > 0.0 && a / b < 60.0 { (a / b * 1000.0 + 0.5) as u32 } else { 0 };
        }
        P::OBJECT_FIT => {
            c.st.object_fit = if istarts(v, "cover") {
                1
            } else if istarts(v, "contain") {
                2
            } else if istarts(v, "none") {
                3
            } else if istarts(v, "scale-down") {
                4
            } else {
                0
            }
        }
        P::GRID_TEMPLATE_COLUMNS => c.st.grid_cols = rc(v),
        P::GRID_TEMPLATE_ROWS => c.st.grid_rows = rc(v),
        P::GRID_TEMPLATE_AREAS => c.st.grid_areas = rc(v),
        P::GRID_AUTO_COLUMNS => c.st.grid_acols = rc(v),
        P::GRID_AUTO_ROWS => c.st.grid_arows = rc(v),
        P::GRID_AUTO_FLOW => c.st.grid_flow = (icontains(v, "column") as u8) | ((icontains(v, "dense") as u8) << 1),
        P::GRID_TEMPLATE | P::GRID => {
            if istarts(v, "none") {
                c.st.grid_rows = None;
                c.st.grid_cols = None;
                c.st.grid_areas = None;
                return;
            }
            if prop == P::GRID && icontains(v, "auto-flow") {
                return; // forma de fluxo: rara
            }
            let mut t = v;
            let mut q = false;
            let mut sl = None;
            for (i, ch) in v.char_indices() {
                if ch == '"' || ch == '\'' {
                    q = !q;
                } else if ch == '/' && !q {
                    sl = Some(i);
                    break;
                }
            }
            if let Some(s) = sl {
                c.st.grid_cols = rc(v[s + 1..].trim());
                t = &v[..s];
            }
            if t.contains('"') || t.contains('\'') {
                let mut areas = String::new();
                let mut rowsz = String::new();
                let tb = t.as_bytes();
                let mut p = 0;
                while p < tb.len() {
                    if tb[p] == b'"' || tb[p] == b'\'' {
                        let qc = tb[p];
                        let e = match tb[p + 1..].iter().position(|&x| x == qc) {
                            Some(e) => p + 1 + e,
                            None => break,
                        };
                        areas.push_str(&t[p..=e]);
                        areas.push(' ');
                        p = e + 1;
                        while p < tb.len() && tb[p] == b' ' {
                            p += 1;
                        }
                        let s0 = p;
                        while p < tb.len() && tb[p] != b'"' && tb[p] != b'\'' && tb[p] != b'[' {
                            p += 1;
                        }
                        let sz = t[s0..p].trim_end();
                        if !sz.is_empty() {
                            rowsz.push_str(sz);
                            rowsz.push(' ');
                        } else {
                            rowsz.push_str("auto ");
                        }
                    } else {
                        p += 1;
                    }
                }
                c.st.grid_areas = rc(&areas);
                c.st.grid_rows = rc(&rowsz);
            } else {
                c.st.grid_rows = rc(t.trim());
            }
        }
        P::GRID_COLUMN => {
            c.st.grid_cs = rc(v);
            c.st.grid_ce = None;
        }
        P::GRID_COLUMN_START => c.st.grid_cs = rc(v),
        P::GRID_COLUMN_END => c.st.grid_ce = rc(v),
        P::GRID_ROW => {
            c.st.grid_rs = rc(v);
            c.st.grid_re = None;
        }
        P::GRID_ROW_START => c.st.grid_rs = rc(v),
        P::GRID_ROW_END => c.st.grid_re = rc(v),
        P::GRID_AREA => {
            // "nome" ou "linha-ini / coluna-ini / linha-fim / coluna-fim"
            if !v.contains('/') {
                c.st.grid_area = rc(v);
                c.st.grid_cs = None;
                c.st.grid_rs = None;
                c.st.grid_ce = None;
                c.st.grid_re = None;
                return;
            }
            let part: Vec<&str> = v.splitn(4, '/').map(|s| s.trim()).collect();
            c.st.grid_area = None;
            let mut r = part[0].to_string();
            if part.len() > 2 {
                r.push_str(" / ");
                r.push_str(part[2]);
            }
            c.st.grid_rs = rc(&r);
            c.st.grid_cs = if part.len() > 1 {
                let mut cc = part[1].to_string();
                if part.len() > 3 {
                    cc.push_str(" / ");
                    cc.push_str(part[3]);
                }
                rc(&cc)
            } else {
                None
            };
            c.st.grid_re = None;
            c.st.grid_ce = None;
        }
        P::JUSTIFY_ITEMS | P::JUSTIFY_SELF | P::PLACE_SELF => {
            let mut w = v;
            if prop == P::PLACE_SELF {
                let a = align_kw(v);
                c.st.align_self = if a == AI_BASELINE { AI_STRETCH } else { a };
                if let Some(sp) = v.find(' ') {
                    w = &v[sp + 1..];
                }
            }
            let j = if istarts(w, "center") {
                AI_CENTER
            } else if istarts(w, "start") || istarts(w, "flex-start") || istarts(w, "left") || istarts(w, "self-start") {
                AI_START
            } else if istarts(w, "end") || istarts(w, "flex-end") || istarts(w, "right") || istarts(w, "self-end") {
                AI_END
            } else if istarts(w, "auto") || istarts(w, "normal") {
                if prop == P::JUSTIFY_ITEMS {
                    AI_STRETCH
                } else {
                    255
                }
            } else {
                AI_STRETCH
            };
            if prop == P::JUSTIFY_ITEMS {
                c.st.justify_items = j;
            } else {
                c.st.justify_self = j;
            }
        }
        P::ORDER => c.st.order = atoi(v),
        P::Z_INDEX => c.st.z_index = atoi(v),
        P::OPACITY => {
            let mut j = 0;
            if let Some(mut num) = parse_num(v.as_bytes(), &mut j) {
                if j < v.len() && v.as_bytes()[j] == b'%' {
                    num /= 100;
                }
                c.st.opacity = clamp255(num * 255 / 1000);
            }
        }
        P::VERTICAL_ALIGN => {
            c.st.valign = if ieq(v, "top") || ieq(v, "text-top") {
                VA_TOP
            } else if ieq(v, "middle") {
                VA_MIDDLE
            } else if ieq(v, "bottom") || ieq(v, "text-bottom") {
                VA_BOTTOM
            } else if ieq(v, "sub") {
                VA_SUB
            } else if ieq(v, "super") {
                VA_SUPER
            } else {
                VA_BASELINE
            }
        }
        P::MASK => {
            c.st.masked = !ieq(v, "none");
            c.st.mask_url = None;
            c.st.mask_rep = 3;
            c.st.mask_szk = 0;
            c.st.mask_px = Len::px(0);
            c.st.mask_py = Len::px(0);
            if c.st.masked {
                set_layer(c, v, true);
            }
        }
        P::MASK_IMAGE => {
            c.st.masked = !ieq(v, "none");
            c.st.mask_url = if istarts(v, "url(") { css_url(c, v) } else { None };
        }
        P::MASK_SIZE | P::BACKGROUND_SIZE => {
            let tok = split_tokens(v, 8);
            if let Some((k, w, h)) = set_size(c, &tok) {
                if prop == P::MASK_SIZE {
                    c.st.mask_szk = k;
                    c.st.mask_sw = w;
                    c.st.mask_sh = h;
                } else {
                    c.st.bg_szk = k;
                    c.st.bg_sw = w;
                    c.st.bg_sh = h;
                }
            }
        }
        P::MASK_POSITION | P::BACKGROUND_POSITION => {
            let tok = split_tokens(v, 8);
            if let Some((x, y)) = set_pos(c, &tok) {
                if prop == P::MASK_POSITION {
                    c.st.mask_px = x;
                    c.st.mask_py = y;
                } else {
                    c.st.bg_px = x;
                    c.st.bg_py = y;
                }
            }
        }
        P::MASK_REPEAT | P::BACKGROUND_REPEAT => {
            let tok = split_tokens(v, 8);
            let r = if tok.len() == 2 {
                let a = set_repeat(tok[0]).unwrap_or(0);
                let b = set_repeat(tok[1]).unwrap_or(0);
                Some((a & 1) | (b & 2))
            } else {
                tok.first().and_then(|t| set_repeat(t))
            };
            if let Some(r) = r {
                if prop == P::MASK_REPEAT {
                    c.st.mask_rep = r;
                } else {
                    c.st.bg_rep = r;
                }
            }
        }
        P::TRANSFORM | P::TRANSLATE => {
            // so translacoes: translate(x[, y]), translateX/Y, translate3d; o resto e ignorado
            c.st.tx = Len::px(0);
            c.st.ty = Len::px(0);
            if prop == P::TRANSLATE {
                let tok = split_tokens(v, 3);
                if let Some(l) = tok.first().and_then(|t| parse_len(c, t)) {
                    c.st.tx = l;
                }
                if let Some(l) = tok.get(1).and_then(|t| parse_len(c, t)) {
                    c.st.ty = l;
                }
                return;
            }
            let vb = v.as_bytes();
            let mut q = 0;
            while q < vb.len() {
                let r = &vb[q..];
                let isx = istarts_b(r, "translatex(");
                let isy = istarts_b(r, "translatey(");
                let both = istarts_b(r, "translate(") || istarts_b(r, "translate3d(");
                if !isx && !isy && !both {
                    q += 1;
                    continue;
                }
                let a = q + r.iter().position(|&x| x == b'(').unwrap() + 1;
                let mut e = a;
                let mut d = 0;
                while e < vb.len() && !(vb[e] == b')' && d == 0) {
                    if vb[e] == b'(' {
                        d += 1;
                    } else if vb[e] == b')' {
                        d -= 1;
                    }
                    e += 1;
                }
                let tok = split_tokens(sub(v, a, e), 3);
                let add = |l: &mut Len, t: Option<&&str>, c: &Ctx| {
                    if let Some(x) = t.and_then(|t| parse_len(c, t)) {
                        l.px += x.px;
                        l.pct += x.pct;
                    }
                };
                let (mut tx, mut ty) = (c.st.tx, c.st.ty);
                if isx {
                    add(&mut tx, tok.first(), c);
                }
                if isy {
                    add(&mut ty, tok.first(), c);
                }
                if both {
                    add(&mut tx, tok.first(), c);
                    add(&mut ty, tok.get(1), c);
                }
                c.st.tx = tx;
                c.st.ty = ty;
                q = e;
            }
        }
        P::CURSOR => c.st.cursor_pointer = ieq(v, "pointer"),
        P::CLIP => {
            if istarts(v, "rect(") {
                let vb = v.as_bytes();
                let mut j = 5;
                while j < vb.len() && vb[j] == b' ' {
                    j += 1;
                }
                let a = parse_num(vb, &mut j).unwrap_or(1);
                while j < vb.len() && (vb[j] == b' ' || vb[j] == b',' || vb[j].is_ascii_lowercase()) {
                    j += 1;
                }
                let b = parse_num(vb, &mut j).unwrap_or(1);
                if a == 0 && b <= 1000 {
                    c.st.hidden_clip = true;
                }
            }
        }
        P::CLIP_PATH if (istarts(v, "inset(50%") || istarts(v, "inset(100%") || istarts(v, "circle(0")) => {
            c.st.hidden_clip = true;
        }
        _ => {}
    }
}

/// max-content / min-content / fit-content (com ou sem -webkit-/-moz-)
fn content_kw(v: &str) -> Option<u8> {
    let v = v.strip_prefix("-webkit-").or_else(|| v.strip_prefix("-moz-")).unwrap_or(v);
    if ieq(v, "max-content") {
        Some(L_MAXC)
    } else if ieq(v, "min-content") {
        Some(L_MINC)
    } else if ieq(v, "fit-content") || ieq(v, "available") || ieq(v, "fill-available") || istarts(v, "fit-content(") {
        Some(L_FITC)
    } else {
        None
    }
}
fn side(c: &mut Ctx, v: &str, f: impl FnOnce(&mut Style) -> &mut Len) {
    if let Some(l) = parse_len(c, v) {
        *f(c.st) = l;
    }
}
fn pair(c: &mut Ctx, v: &str, f: impl Fn(&mut Style) -> &mut [Len; 4], a: usize, b: usize) {
    let tok = split_tokens(v, 2);
    if let Some(l) = tok.first().and_then(|t| parse_len(c, t)) {
        let arr = f(c.st);
        arr[a] = l;
        arr[b] = l;
    }
    if tok.len() == 2 {
        if let Some(l) = parse_len(c, tok[1]) {
            f(c.st)[b] = l;
        }
    }
}

/// Aplica com var() expandido.
pub(crate) fn apply_value(c: &mut Ctx, prop: P, v: &str) {
    if v.len() >= 4 && v.contains('(') && icontains(v, "var(") {
        let mut b = String::new();
        if expand_vars(c.st, v, &mut b, 0) && !b.is_empty() {
            let b = crate::util::prefix_bytes(&b, 4096).to_string();
            apply_decl(c, prop, &b);
        }
        return;
    }
    apply_decl(c, prop, v);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn colors() {
        assert_eq!(parse_color("#fff"), Some(0xFFFFFFFF));
        assert_eq!(parse_color("#11223380"), Some(0x80112233));
        assert_eq!(parse_color("rgb(255 0 0 / 50%)"), Some(0x7FFF0000));
        assert_eq!(parse_color("rgba(0,0,255,.5)"), Some(0x7F0000FF));
        assert_eq!(parse_color("hsl(120, 100%, 50%)"), Some(0xFF00FF00));
        assert_eq!(parse_color("RebeccaPurple"), Some(0xFF663399));
        assert_eq!(parse_color("transparent"), Some(0));
        let w = parse_color("oklch(1 0 0)").unwrap();
        assert!(w & 0xFFFFFF >= 0xFEFEFE);
        assert_eq!(parse_color("color-mix(in srgb, #000 50%, #fff)").map(|c| c >> 24), Some(255));
        assert_eq!(parse_color("nope"), None);
    }
}
