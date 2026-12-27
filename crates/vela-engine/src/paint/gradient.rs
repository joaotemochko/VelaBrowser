//! linear-gradient() e radial-gradient() de fundo (porte de gradient.c).
//!
//! O layout monta uma tabela de 256 cores ao longo do gradiente; a pintura
//! projeta cada pixel na linha do gradiente e consulta a tabela, so com
//! inteiros. repeating-* repete a tabela no comprimento da ultima parada.

use crate::css::parse_color;
use crate::gfx::{mix, Fb, Rect};
use crate::util::{icontains, istarts, strtod};

pub struct Grad {
    radial: bool,
    repeat: bool,
    sx: i32,
    sy: i32,
    len: i32,
    cx: i32,
    cy: i32,
    rx: i32,
    ry: i32,
    period: i32,
    lut: [u32; 256],
}

fn parse_angle(s: &str) -> Option<i32> {
    let (v, used) = strtod(s);
    if used == 0 {
        return None;
    }
    let e = &s[used..];
    let d = if e.starts_with("deg") {
        v
    } else if e.starts_with("turn") {
        v * 360.0
    } else if e.starts_with("rad") {
        v.to_degrees()
    } else if e.starts_with("grad") {
        v * 0.9
    } else if v == 0.0 && e.is_empty() {
        0.0
    } else {
        return None;
    };
    Some((d * 10.0) as i32)
}

/// fatias de topo separadas por virgula
fn split_args(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut st) = (0i32, 0);
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(s[st..i].trim());
                st = i + 1;
            }
            _ => {}
        }
    }
    out.push(s[st..].trim());
    out
}

fn lerp(a: u32, b: u32, t: i32) -> u32 {
    let mut r = 0u32;
    for sh in (0..32).step_by(8) {
        let ca = ((a >> sh) & 255) as i32;
        let cb = ((b >> sh) & 255) as i32;
        r |= ((ca + (cb - ca) * t / 256) as u32 & 255) << sh;
    }
    r
}

pub fn build(spec: &str, w: i32, h: i32) -> Option<Grad> {
    let radial = icontains(spec, "radial-gradient");
    let repeat = istarts(spec, "repeating-");
    let p = spec.find('(')? + 1;
    if w <= 0 || h <= 0 {
        return None;
    }
    let inner = &spec[p..];
    let inner = &inner[..inner.rfind(')').unwrap_or(inner.len())];
    let a = split_args(inner);
    if a.len() < 2 {
        return None;
    }
    let mut g = Grad { radial, repeat, sx: 0, sy: 0, len: 0, cx: 0, cy: 0, rx: 0, ry: 0, period: 10000, lut: [0; 256] };
    let mut first = 0;
    if !radial {
        let mut deg10 = 1800; // padrao: to bottom
        if let Some(d) = parse_angle(a[0]) {
            deg10 = d;
            first = 1;
        } else if istarts(a[0], "to ") {
            let has = |k: &str| icontains(a[0], k);
            let (top, bot, lef, rig) = (has("top"), has("bottom"), has("left"), has("right"));
            let ang = if top && !lef && !rig {
                0.0
            } else if bot && !lef && !rig {
                180.0
            } else if rig && !top && !bot {
                90.0
            } else if lef && !top && !bot {
                270.0
            } else {
                // cantos: perpendicular a diagonal
                let base = (h as f64).atan2(w as f64).to_degrees();
                if top && rig {
                    90.0 - base
                } else if bot && rig {
                    90.0 + base
                } else if bot && lef {
                    270.0 - base
                } else {
                    270.0 + base
                }
            };
            deg10 = (ang * 10.0) as i32;
            first = 1;
        }
        let r = (deg10 as f64 / 10.0).to_radians();
        let (sx, sy) = (r.sin(), -r.cos());
        g.sx = (sx * 65536.0) as i32;
        g.sy = (sy * 65536.0) as i32;
        g.len = ((w as f64 * sx).abs() + (h as f64 * sy).abs()) as i32;
    } else {
        // forma/tamanho/posicao simplificados (elipse ate o canto mais distante)
        g.cx = w / 2;
        g.cy = h / 2;
        if parse_color(a[0]).is_none() {
            first = 1;
            if let Some(i) = a[0].find("at ") {
                let at = &a[0][i + 3..];
                if at.contains("left") {
                    g.cx = 0;
                }
                if at.contains("right") {
                    g.cx = w;
                }
                if at.contains("top") {
                    g.cy = 0;
                }
                if at.contains("bottom") {
                    g.cy = h;
                }
                let (v, u) = strtod(at);
                if u > 0 && at[u..].starts_with('%') {
                    g.cx = (w as f64 * v / 100.0) as i32;
                    let rest = at[u..].trim_start_matches(|c: char| c != ' ').trim_start();
                    let (v2, _) = strtod(rest);
                    g.cy = (h as f64 * v2 / 100.0) as i32;
                }
            }
        }
        let fx = g.cx.max(w - g.cx);
        let fy = g.cy.max(h - g.cy);
        g.rx = (fx as f64 * std::f64::consts::SQRT_2) as i32;
        g.ry = (fy as f64 * std::f64::consts::SQRT_2) as i32;
        if icontains(a[0], "circle") {
            let r = ((fx as f64).powi(2) + (fy as f64).powi(2)).sqrt() as i32;
            g.rx = r;
            g.ry = r;
        }
        g.rx = g.rx.max(1);
        g.ry = g.ry.max(1);
        g.len = g.rx;
    }
    g.len = g.len.max(1);
    // paradas
    let mut col: Vec<u32> = Vec::new();
    let mut pos: Vec<i32> = Vec::new();
    for s in a.iter().skip(first) {
        if col.len() >= 24 {
            break;
        }
        // cor = ate o primeiro espaco fora de parenteses
        let (mut d, mut e) = (0, 0);
        let b = s.as_bytes();
        while e < b.len() && !(d == 0 && crate::util::is_ws(b[e])) {
            if b[e] == b'(' {
                d += 1;
            } else if b[e] == b')' {
                d -= 1;
            }
            e += 1;
        }
        let Some(c) = parse_color(&s[..e]) else { continue }; // "50%" sozinho: dica (ignorada)
        col.push(c);
        pos.push(-1);
        let rest = s[e..].trim_start();
        let to_pos = |v: f64, pct: bool, len: i32| if pct { (v * 100.0) as i32 } else { (v * 10000.0 / len as f64) as i32 };
        let (v, u) = strtod(rest);
        if u > 0 {
            let n = pos.len();
            pos[n - 1] = to_pos(v, rest[u..].starts_with('%'), g.len);
            // segunda posicao (parada dupla)
            let r2 = rest[u..].trim_start_matches(|c: char| c != ' ').trim_start();
            let (v2, u2) = strtod(r2);
            if u2 > 0 && col.len() < 24 {
                col.push(c);
                pos.push(to_pos(v2, r2[u2..].starts_with('%'), g.len));
            }
        }
    }
    if col.is_empty() {
        return None;
    }
    if col.len() == 1 {
        col.push(col[0]);
        pos.push(-1);
    }
    let ns = col.len();
    if pos[0] < 0 {
        pos[0] = 0;
    }
    if pos[ns - 1] < 0 {
        pos[ns - 1] = 10000;
    }
    for i in 1..ns {
        if pos[i] >= 0 && pos[i] < pos[i - 1] {
            pos[i] = pos[i - 1];
        }
    }
    // posicoes que faltam: distribuidas entre as conhecidas
    let mut i = 1;
    while i < ns {
        if pos[i] >= 0 {
            i += 1;
            continue;
        }
        let mut j = i;
        while pos[j] < 0 {
            j += 1;
        }
        for m in i..j {
            pos[m] = pos[i - 1] + (pos[j] - pos[i - 1]) * (m - i + 1) as i32 / (j - i + 1) as i32;
        }
        i = j + 1;
    }
    let mut span = 10000;
    if repeat {
        span = pos[ns - 1] - pos[0];
        if span <= 0 {
            span = 10000;
        }
    }
    g.period = span;
    for t in 0..256 {
        let x = if repeat { pos[0] } else { 0 } + (t as i64 * span as i64 / 255) as i32;
        let c = if x <= pos[0] {
            col[0]
        } else if x >= pos[ns - 1] {
            col[ns - 1]
        } else {
            let mut i = 1;
            while i < ns - 1 && pos[i] < x {
                i += 1;
            }
            let (a0, a1) = (pos[i - 1], pos[i]);
            if a1 > a0 {
                lerp(col[i - 1], col[i], ((x - a0) as i64 * 256 / (a1 - a0) as i64) as i32)
            } else {
                col[i]
            }
        };
        g.lut[t] = c;
    }
    Some(g)
}

fn in_round(x: i32, y: i32, w: i32, h: i32, r: i32) -> bool {
    if r <= 0 {
        return true;
    }
    let cx = if x < r {
        r
    } else if x >= w - r {
        w - r - 1
    } else {
        x
    };
    let cy = if y < r {
        r
    } else if y >= h - r {
        h - r - 1
    } else {
        y
    };
    let (dx, dy) = (x - cx, y - cy);
    dx * dx + dy * dy <= r * r
}

fn isqrt(mut dd: u64) -> u64 {
    let (mut s, mut bit) = (0u64, 1u64 << 62);
    while bit > dd {
        bit >>= 2;
    }
    while bit != 0 {
        if dd >= s + bit {
            dd -= s + bit;
            s = (s >> 1) + bit;
        } else {
            s >>= 1;
        }
        bit >>= 2;
    }
    s
}

pub fn draw(fb: &mut Fb, g: &Grad, bx: Rect, radius: i32, alpha: u8) {
    let r = bx.and(fb.clip);
    let radius = radius.min(bx.h / 2).min(bx.w / 2);
    let (w, h) = (bx.w, bx.h);
    for y in r.y..r.y + r.h {
        let ly = y - bx.y;
        for x in r.x..r.x + r.w {
            let lx = x - bx.x;
            if radius > 0 && !in_round(lx, ly, w, h, radius) {
                continue;
            }
            let mut t: i64 = if !g.radial {
                let d = ((2 * lx + 1 - w) as i64 * g.sx as i64 + (2 * ly + 1 - h) as i64 * g.sy as i64) / 2;
                (128 * 65536 + d * 256 / g.len as i64) >> 16
            } else {
                let dx = (lx - g.cx) as i64 * 65536 / g.rx as i64;
                let dy = (ly - g.cy) as i64 * 65536 / g.ry as i64;
                let dd = (dx * dx + dy * dy) as u64;
                ((isqrt(dd) * 255) >> 16) as i64
            };
            if g.repeat {
                t = (t * 10000 / g.period as i64).rem_euclid(256);
            } else {
                t = t.clamp(0, 255);
            }
            let c = g.lut[t as usize];
            let mut a = c >> 24;
            if alpha < 255 {
                a = a * alpha as u32 / 255;
            }
            if a == 0 {
                continue;
            }
            let i = fb.idx(x, y);
            fb.px[i] = if a >= 255 { c & 0xFFFFFF } else { mix(fb.px[i], c & 0xFFFFFF, a) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linear_to_right() {
        let g = build("linear-gradient(to right, #000, #fff)", 100, 10).unwrap();
        let mut px = vec![0u32; 100 * 10];
        let mut fb = Fb::new(&mut px, 100, 10);
        draw(&mut fb, &g, Rect { x: 0, y: 0, w: 100, h: 10 }, 0, 255);
        assert!(px[0] & 0xFF < 10);
        assert!(px[99] & 0xFF > 245);
        assert!(build("radial-gradient(circle at 50% 50%, red 0%, blue 100%)", 20, 20).is_some());
        assert!(build("repeating-linear-gradient(45deg, red 0 10px, blue 10px 20px)", 20, 20).is_some());
    }
}
