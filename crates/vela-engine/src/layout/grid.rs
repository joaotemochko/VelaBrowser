//! CSS Grid (porte de grid.c): a parte do Grid Layout 1 que a web usa.
//!
//! - faixas: px % em rem fr auto min-content max-content minmax()
//!   fit-content(), repeat(N | auto-fill | auto-fit, ...) e nomes de linha
//! - areas: grid-template-areas, grid-area: nome
//! - posicao: numero (negativo conta do fim), span N, span nome, nomes
//! - automatico: grid-auto-flow row | column [dense], faixas implicitas
//! - tamanhos: base/limite por faixa, itens de varias faixas distribuem o
//!   que falta, fr divide a sobra, auto estica quando nao ha fr
//! - alinhamento: justify-items/-self, align-items/-self, justify-content

use super::{res, FItem, Layout, BIG};
use crate::css::*;
use crate::dom::{NodeId, NONE};

const GMAX: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum TT {
    #[default]
    Fixed,
    Fr,
    Auto,
    MinC,
    MaxC,
    FitC,
}
#[derive(Clone, Copy, Debug, Default)]
struct Track {
    mint: TT,
    maxt: TT,
    minv: i32,
    maxv: i32,
}
#[derive(Default)]
struct Axis {
    t: Vec<Track>,
    names: Vec<(String, usize)>,
    autorep_from: Option<usize>,
    autorep_len: usize,
    autofit: bool,
}
struct GArea {
    name: String,
    r0: usize,
    r1: usize,
    c0: usize,
    c1: usize,
}

fn ieqn(s: &[u8], p: &str) -> bool {
    s.len() >= p.len() && s[..p.len()].eq_ignore_ascii_case(p.as_bytes())
}

// ------------------------------------------------------------ calc()
struct Calc<'a> {
    s: &'a [u8],
    p: usize,
    base: i32,
    font: i32,
}
impl Calc<'_> {
    fn ws(&mut self) {
        while self.p < self.s.len() && self.s[self.p] == b' ' {
            self.p += 1;
        }
    }
    fn atom(&mut self) -> f64 {
        self.ws();
        let s = self.s;
        if self.p < s.len() && s[self.p] == b'(' {
            self.p += 1;
            let r = self.expr();
            while self.p < s.len() && s[self.p] != b')' {
                self.p += 1;
            }
            if self.p < s.len() {
                self.p += 1;
            }
            return r;
        }
        let rest = &s[self.p..];
        let fnk = if ieqn(rest, "calc(") {
            self.p += 5;
            1
        } else if ieqn(rest, "min(") {
            self.p += 4;
            2
        } else if ieqn(rest, "max(") {
            self.p += 4;
            3
        } else if ieqn(rest, "clamp(") {
            self.p += 6;
            4
        } else {
            0
        };
        if fnk != 0 {
            let mut args = Vec::new();
            loop {
                args.push(self.expr());
                self.ws();
                if self.p < s.len() && s[self.p] == b',' {
                    self.p += 1;
                    continue;
                }
                if self.p < s.len() && s[self.p] == b')' {
                    self.p += 1;
                }
                break;
            }
            return match fnk {
                1 => args[0],
                2 => args.iter().cloned().fold(f64::INFINITY, f64::min),
                3 => args.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
                _ => {
                    let g = |i: usize| args.get(i).copied().unwrap_or(0.0);
                    g(1).clamp(g(0), g(2).max(g(0)))
                }
            };
        }
        let (mut num, mut frac, mut neg) = (0.0, 0.1, false);
        if self.p < s.len() && (s[self.p] == b'-' || s[self.p] == b'+') {
            neg = s[self.p] == b'-';
            self.p += 1;
        }
        while self.p < s.len() && s[self.p].is_ascii_digit() {
            num = num * 10.0 + (s[self.p] - b'0') as f64;
            self.p += 1;
        }
        if self.p < s.len() && s[self.p] == b'.' {
            self.p += 1;
            while self.p < s.len() && s[self.p].is_ascii_digit() {
                num += (s[self.p] - b'0') as f64 * frac;
                frac /= 10.0;
                self.p += 1;
            }
        }
        if neg {
            num = -num;
        }
        let rest = &s[self.p..];
        if ieqn(rest, "rem") {
            num *= 16.0;
            self.p += 3;
        } else if ieqn(rest, "em") {
            num *= self.font as f64;
            self.p += 2;
        } else if ieqn(rest, "px") {
            self.p += 2;
        } else if ieqn(rest, "vw") {
            num = num * vw() as f64 / 100.0;
            self.p += 2;
        } else if ieqn(rest, "vh") {
            num = num * vh() as f64 / 100.0;
            self.p += 2;
        } else if rest.first() == Some(&b'%') {
            num = if self.base >= BIG { 0.0 } else { num * self.base as f64 / 100.0 };
            self.p += 1;
        }
        num
    }
    fn term(&mut self) -> f64 {
        let mut r = self.atom();
        loop {
            self.ws();
            match self.s.get(self.p) {
                Some(&op @ (b'*' | b'/')) => {
                    self.p += 1;
                    let b = self.atom();
                    r = if op == b'*' {
                        r * b
                    } else if b != 0.0 {
                        r / b
                    } else {
                        r
                    };
                }
                _ => break,
            }
        }
        r
    }
    fn expr(&mut self) -> f64 {
        let mut r = self.term();
        loop {
            self.ws();
            match (self.s.get(self.p), self.s.get(self.p + 1)) {
                (Some(&op @ (b'+' | b'-')), Some(b' ')) => {
                    self.p += 1;
                    let b = self.term();
                    r = if op == b'+' { r + b } else { r - b };
                }
                _ => break,
            }
        }
        r
    }
}

/// um valor de tamanho: 120px, 50%, 1.5fr, 2em, auto, min-content...
fn size_val(s: &str, base: i32, font: i32) -> (TT, i32) {
    let s = s.trim();
    let b = s.as_bytes();
    if ieqn(b, "auto") {
        return (TT::Auto, 0);
    }
    if ieqn(b, "min-content") {
        return (TT::MinC, 0);
    }
    if ieqn(b, "max-content") {
        return (TT::MaxC, 0);
    }
    if ieqn(b, "calc(") || ieqn(b, "min(") || ieqn(b, "max(") || ieqn(b, "clamp(") {
        let r = Calc { s: b, p: 0, base, font }.expr();
        return (TT::Fixed, if r > 0.0 { (r + 0.5) as i32 } else { 0 });
    }
    let (num, used) = crate::util::strtod(s);
    if used == 0 || !b[..used].iter().any(|c| c.is_ascii_digit()) {
        return (TT::Auto, 0);
    }
    let u = &b[used..];
    if ieqn(u, "fr") {
        return (TT::Fr, (num * 100.0) as i32);
    }
    let v = if ieqn(u, "rem") {
        num * 16.0
    } else if ieqn(u, "em") {
        num * font as f64
    } else if ieqn(u, "vw") {
        num * vw() as f64 / 100.0
    } else if ieqn(u, "vh") {
        num * vh() as f64 / 100.0
    } else if u.first() == Some(&b'%') {
        if base >= BIG {
            0.0
        } else {
            num * base as f64 / 100.0
        }
    } else {
        num
    };
    (TT::Fixed, (v as i32).max(0))
}

/// uma faixa: tamanho simples, minmax(a, b) ou fit-content(x)
fn track_of(s: &str, base: i32, font: i32) -> Track {
    let s = s.trim();
    let b = s.as_bytes();
    if b.len() > 7 && ieqn(b, "minmax(") {
        let inner = &s[7..s.rfind(')').unwrap_or(s.len()).max(7)];
        let mut depth = 0;
        let mut comma = inner.len();
        for (i, c) in inner.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                ',' if depth == 0 => {
                    comma = i;
                    break;
                }
                _ => {}
            }
        }
        let (mint, minv) = size_val(&inner[..comma], base, font);
        let (maxt, maxv) = size_val(inner.get(comma + 1..).unwrap_or(""), base, font);
        let mut t = Track { mint, minv, maxt, maxv };
        if t.mint == TT::Fr {
            t.mint = TT::Auto; // fr nao vale como minimo
            t.minv = 0;
        }
        return t;
    }
    if b.len() > 12 && ieqn(b, "fit-content(") {
        let (_, v) = size_val(&s[12..s.len() - 1], base, font);
        return Track { mint: TT::Auto, minv: 0, maxt: TT::FitC, maxv: v };
    }
    let (t, v) = size_val(s, base, font);
    let mut tr = Track { mint: t, minv: v, maxt: t, maxv: v };
    if tr.mint == TT::Fr {
        tr.mint = TT::Auto; // 1fr = minmax(auto, 1fr)
        tr.minv = 0;
    }
    tr
}

/// tokens de faixa (respeita parenteses; [nomes] sao um token)
fn tokens(s: &str) -> Vec<&str> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut p = 0;
    while p < b.len() {
        while p < b.len() && (b[p] == b' ' || b[p] == b'\t' || b[p] == b'\n' || b[p] == b'\r' || b[p] == b',') {
            p += 1;
        }
        if p >= b.len() {
            break;
        }
        let st = p;
        if b[p] == b'[' {
            while p < b.len() && b[p] != b']' {
                p += 1;
            }
            p = (p + 1).min(b.len());
            out.push(&s[st..p]);
            continue;
        }
        let mut depth = 0;
        while p < b.len() && (depth > 0 || !matches!(b[p], b' ' | b'\t' | b'\n' | b'[')) {
            if b[p] == b'(' {
                depth += 1;
            } else if b[p] == b')' {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            p += 1;
        }
        if p == st {
            p += 1;
            continue;
        }
        out.push(&s[st..p]);
    }
    out
}
fn names_of(tok: &str) -> impl Iterator<Item = &str> {
    tok.trim_start_matches('[').trim_end_matches(']').split_whitespace()
}

/// grid-template-columns/rows. `avail`: espaco do eixo (para auto-fill)
fn parse_tracks(spec: Option<&str>, avail: i32, gap: i32, font: i32) -> Axis {
    let mut ax = Axis::default();
    let Some(spec) = spec else { return ax };
    if ["none", "subgrid", "masonry"].iter().any(|k| crate::util::istarts(spec, k)) {
        return ax;
    }
    for tok in tokens(spec) {
        if ax.t.len() >= GMAX {
            break;
        }
        if tok.starts_with('[') {
            for n in names_of(tok) {
                ax.names.push((n.to_string(), ax.t.len()));
            }
            continue;
        }
        let tb = tok.as_bytes();
        if tb.len() > 7 && ieqn(tb, "repeat(") {
            let a = &tok[7..];
            let autofill = crate::util::istarts(a, "auto-fill");
            let autofit = crate::util::istarts(a, "auto-fit");
            let mut count = if autofill || autofit { 0 } else { crate::util::atoi(a).max(0) as usize };
            let Some(c) = a.find(',') else { continue };
            let body = &a[c + 1..a.rfind(')').unwrap_or(a.len()).max(c + 1)];
            let mut bt: Vec<Track> = Vec::new();
            let mut bnames: Vec<(String, usize)> = Vec::new();
            for bt_tok in tokens(body) {
                if bt.len() >= 16 {
                    break;
                }
                if bt_tok.starts_with('[') {
                    for n in names_of(bt_tok) {
                        bnames.push((n.to_string(), bt.len()));
                    }
                    continue;
                }
                bt.push(track_of(bt_tok, avail, font));
            }
            if bt.is_empty() {
                continue;
            }
            if autofill || autofit {
                // quantas repeticoes cabem: pelo minimo (ou maximo) fixo de cada faixa
                let mut one: i32 = bt
                    .iter()
                    .map(|t| {
                        if t.mint == TT::Fixed {
                            t.minv
                        } else if t.maxt == TT::Fixed {
                            t.maxv
                        } else {
                            0
                        }
                    })
                    .sum();
                one += gap * bt.len() as i32;
                count = if one <= gap * bt.len() as i32 || avail >= BIG { 1 } else { (((avail + gap) / one).max(1)) as usize };
                ax.autorep_from = Some(ax.t.len());
                ax.autofit = autofit;
            }
            count = count.min(GMAX);
            for _ in 0..count {
                if ax.t.len() >= GMAX {
                    break;
                }
                for (n, l) in &bnames {
                    ax.names.push((n.clone(), ax.t.len() + l));
                }
                for t in &bt {
                    if ax.t.len() < GMAX {
                        ax.t.push(*t);
                    }
                }
            }
            if let Some(f) = ax.autorep_from {
                if ax.autorep_len == 0 {
                    ax.autorep_len = ax.t.len() - f;
                }
            }
            continue;
        }
        ax.t.push(track_of(tok, avail, font));
    }
    ax
}

/// grid-template-areas: "a a b" "c c b"
fn parse_areas(spec: Option<&str>) -> (Vec<GArea>, usize, usize) {
    let mut out: Vec<GArea> = Vec::new();
    let (mut r, mut maxc) = (0, 0);
    let Some(spec) = spec else { return (out, 0, 0) };
    if crate::util::istarts(spec, "none") {
        return (out, 0, 0);
    }
    let b = spec.as_bytes();
    let mut p = 0;
    while p < b.len() {
        if b[p] != b'"' && b[p] != b'\'' {
            p += 1;
            continue;
        }
        let q = b[p];
        p += 1;
        let st = p;
        while p < b.len() && b[p] != q {
            p += 1;
        }
        let row = &spec[st..p];
        let mut c = 0;
        for name in row.split_whitespace() {
            if !name.starts_with('.') {
                if let Some(a) = out.iter_mut().find(|a| a.name == name) {
                    a.r1 = a.r1.max(r + 1);
                    a.c1 = a.c1.max(c + 1);
                    a.c0 = a.c0.min(c);
                } else if out.len() < 48 {
                    out.push(GArea { name: name.to_string(), r0: r, r1: r + 1, c0: c, c1: c + 1 });
                }
            }
            c += 1;
        }
        maxc = maxc.max(c);
        r += 1;
        p += 1;
    }
    (out, r, maxc)
}

/// kind: 0 auto, 1 numero, 2 span, 3 nome, 4 span nome
#[derive(Clone, Default)]
struct GLine {
    kind: u8,
    n: i32,
    name: String,
}
fn parse_line(s: &str) -> GLine {
    let s = s.trim();
    let mut g = GLine::default();
    if s.is_empty() || crate::util::istarts(s, "auto") {
        return g;
    }
    let (span, rest) = if crate::util::istarts(s, "span") { (true, s[4..].trim_start()) } else { (false, s) };
    let rb = rest.as_bytes();
    let neg = rb.first() == Some(&b'-');
    let digits = rb.iter().skip(neg as usize).take_while(|c| c.is_ascii_digit()).count();
    let end = neg as usize + digits;
    if digits > 0 && (end >= rb.len() || rb[end] == b' ') {
        let num: i32 = rest[neg as usize..end].parse().unwrap_or(0);
        g.kind = if span { 2 } else { 1 };
        g.n = if neg { -num } else { num };
        if g.kind == 2 && g.n < 1 {
            g.n = 1;
        }
        return g;
    }
    g.name = crate::util::prefix_bytes(rest, 39).to_string();
    g.kind = if span { 4 } else { 3 };
    g.n = 1;
    g
}
/// "a / b" -> as duas pontas
fn parse_pair(v: Option<&str>) -> (GLine, GLine) {
    let Some(v) = v else { return Default::default() };
    match v.find('/') {
        Some(i) => (parse_line(&v[..i]), parse_line(&v[i + 1..])),
        None => {
            let a = parse_line(v);
            let b = if a.kind == 3 { a.clone() } else { GLine::default() }; // "nome" sozinho: ate nome-end
            (a, b)
        }
    }
}

/// linha (0-based) para um nome: nome de linha, area-start/-end
fn find_line(ax: &Axis, areas: &[GArea], is_row: bool, name: &str, end_side: bool) -> Option<usize> {
    if let Some((_, l)) = ax.names.iter().find(|(n, _)| n == name) {
        return Some(*l);
    }
    let (base, want_end) = if let Some(b) = name.strip_suffix("-start") {
        (b, false)
    } else if let Some(b) = name.strip_suffix("-end") {
        (b, true)
    } else {
        (name, end_side)
    };
    if let Some(a) = areas.iter().find(|a| a.name == base) {
        return Some(match (is_row, want_end) {
            (true, true) => a.r1,
            (true, false) => a.r0,
            (false, true) => a.c1,
            (false, false) => a.c0,
        });
    }
    // area implicita pelos nomes de linha
    let nm = format!("{base}{}", if want_end { "-end" } else { "-start" });
    ax.names.iter().find(|(n, _)| *n == nm).map(|(_, l)| *l)
}

/// inicio (None = automatico) e span
fn resolve(s: &GLine, e: &GLine, ax: &Axis, areas: &[GArea], is_row: bool, nexp: usize) -> (Option<usize>, usize) {
    let num = |n: i32| -> Option<usize> {
        let v = if n > 0 { n - 1 } else { nexp as i32 + 1 + n };
        (v >= 0).then_some(v as usize)
    };
    let a = match s.kind {
        1 => num(s.n),
        3 => find_line(ax, areas, is_row, &s.name, false),
        _ => None,
    };
    let b = match e.kind {
        1 => num(e.n),
        3 => find_line(ax, areas, is_row, &e.name, true),
        _ => None,
    };
    let mut sp = 1usize;
    if s.kind == 2 || s.kind == 4 {
        sp = s.n.max(1) as usize;
    }
    if e.kind == 2 || e.kind == 4 {
        sp = e.n.max(1) as usize;
    }
    match (a, b) {
        (Some(mut a), Some(mut b)) => {
            if b < a {
                std::mem::swap(&mut a, &mut b);
            }
            if b == a {
                b = a + 1;
            }
            (Some(a), b - a)
        }
        (Some(a), None) => (Some(a), sp),
        (None, Some(b)) => (Some(b.saturating_sub(sp)), sp),
        _ => (None, sp),
    }
}

struct Occ {
    cell: Vec<bool>,
    rows: usize,
    cols: usize,
}
impl Occ {
    fn grow(&mut self, rows: usize) {
        if rows > self.rows {
            self.rows = rows.next_power_of_two().max(8);
            self.cell.resize(self.rows * self.cols, false);
        }
    }
    fn free(&mut self, r: usize, c: usize, rs: usize, cs: usize) -> bool {
        if c + cs > self.cols {
            return false;
        }
        self.grow(r + rs);
        (r..r + rs).all(|i| (c..c + cs).all(|j| !self.cell[i * self.cols + j]))
    }
    fn mark(&mut self, r: usize, c: usize, rs: usize, cs: usize) {
        self.grow(r + rs);
        for i in r..r + rs {
            for j in c..(c + cs).min(self.cols) {
                self.cell[i * self.cols + j] = true;
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Size {
    base: i32,
    limit: i32,
    fr: i32,
    grows: bool,
}
fn init_sizes(t: &[Track]) -> Vec<Size> {
    t.iter()
        .map(|t| {
            let mut s = Size { base: if t.mint == TT::Fixed { t.minv } else { 0 }, ..Default::default() };
            match t.maxt {
                TT::Fixed => s.limit = t.maxv.max(s.base),
                TT::Fr => {
                    s.fr = if t.maxv > 0 { t.maxv } else { 100 };
                    s.limit = BIG;
                }
                TT::FitC => {
                    s.limit = t.maxv;
                    s.grows = true;
                }
                _ => {
                    s.limit = -1; // decidido pelos itens
                    s.grows = true;
                }
            }
            s
        })
        .collect()
}
/// itens de uma faixa so: base >= min-content, limite >= max-content
fn size_single(sz: &mut [Size], t: &[Track], k: usize, mn: i32, mx: i32) {
    let s = &mut sz[k];
    match t[k].mint {
        TT::Auto | TT::MinC => s.base = s.base.max(mn),
        TT::MaxC => s.base = s.base.max(mx),
        _ => {}
    }
    match t[k].maxt {
        TT::Auto | TT::MaxC => s.limit = s.limit.max(mx),
        TT::MinC => s.limit = s.limit.max(mn),
        TT::FitC => {
            let f = mx.min(t[k].maxv).max(mn);
            if f > s.limit || s.limit == t[k].maxv {
                s.limit = f;
            }
        }
        _ => {}
    }
}
/// itens de varias faixas: o que falta de minimo vai para as que crescem
fn size_span(sz: &mut [Size], from: usize, n: usize, gap: i32, need: i32) {
    let r = from..(from + n).min(sz.len());
    let mut have = gap * (n as i32 - 1);
    let mut growers = 0;
    for k in r.clone() {
        have += sz[k].base;
        if sz[k].grows && sz[k].fr == 0 {
            growers += 1;
        }
    }
    if need <= have {
        return;
    }
    let extra = need - have;
    if growers == 0 {
        growers = sz[r.clone()].iter().filter(|s| s.fr != 0).count();
    }
    if growers == 0 {
        growers = n;
    }
    for k in r {
        let s = &mut sz[k];
        let take = (s.grows && s.fr == 0) || growers == n || (s.fr != 0 && growers != n);
        if take {
            s.base += extra / growers as i32;
            if s.limit >= 0 && s.limit < s.base && s.fr == 0 {
                s.limit = s.base;
            }
        }
    }
}
/// espaco final: crescimento ate o limite, fr divide a sobra
fn finish_sizes(sz: &mut [Size], avail: i32, gap: i32, stretch_auto: bool) {
    let n = sz.len();
    for s in sz.iter_mut() {
        if s.limit < 0 {
            s.limit = s.base;
        }
    }
    let used: i32 = gap * (n as i32 - 1).max(0) + sz.iter().map(|s| s.base).sum::<i32>();
    if avail >= BIG {
        // tamanho indefinido (medicao): cada faixa no limite
        for s in sz.iter_mut() {
            if s.fr == 0 && s.limit < BIG {
                s.base = s.base.max(s.limit);
            }
        }
        return;
    }
    let mut free_sp = avail - used;
    // 1) faixas nao fr crescem ate o limite
    for _ in 0..4 {
        if free_sp <= 0 {
            break;
        }
        let g = sz.iter().filter(|s| s.fr == 0 && s.base < s.limit).count() as i32;
        if g == 0 {
            break;
        }
        let share = (free_sp / g).max(1);
        for s in sz.iter_mut() {
            if free_sp <= 0 {
                break;
            }
            if s.fr != 0 || s.base >= s.limit {
                continue;
            }
            let d = (s.limit - s.base).min(share).min(free_sp);
            s.base += d;
            free_sp -= d;
        }
    }
    // 2) fr: a sobra pelos pesos; faixa cujo minimo e maior sai da divisao
    let tot_fr: i32 = sz.iter().map(|s| s.fr).sum();
    if tot_fr > 0 {
        let mut space = free_sp + sz.iter().filter(|s| s.fr != 0).map(|s| s.base).sum::<i32>();
        let mut fr_left = tot_fr;
        let mut fixed = vec![false; n];
        for _ in 0..4 {
            let mut changed = false;
            for k in 0..n {
                if sz[k].fr == 0 || fixed[k] {
                    continue;
                }
                let want = if fr_left > 0 { (space as i64 * sz[k].fr as i64 / fr_left as i64) as i32 } else { 0 };
                if sz[k].base > want {
                    fixed[k] = true;
                    space -= sz[k].base;
                    fr_left -= sz[k].fr;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        for k in 0..n {
            if sz[k].fr == 0 || fixed[k] {
                continue;
            }
            let want = if fr_left > 0 { (space as i64 * sz[k].fr as i64 / fr_left as i64) as i32 } else { 0 };
            sz[k].base = sz[k].base.max(want);
        }
        return;
    }
    // 3) sem fr: auto estica para preencher
    if stretch_auto && free_sp > 0 {
        let g = sz.iter().filter(|s| s.grows).count() as i32;
        if g > 0 {
            for s in sz.iter_mut().filter(|s| s.grows) {
                s.base += free_sp / g;
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Place {
    r: usize,
    c: usize,
    rs: usize,
    cs: usize,
    mn: i32,
    mx: i32,
    h: i32,
}

impl Layout<'_> {
    /// numero de nos da subarvore (ate `cap`)
    fn subtree_size(&self, root: NodeId, cap: usize) -> usize {
        let mut k = 0;
        let mut n = root;
        while k < cap {
            n = self.d.next_in_tree(n, root);
            if n == NONE {
                break;
            }
            k += 1;
        }
        k
    }
    fn grid_item_width(&self, f: &FItem, aw: i32) -> i32 {
        if f.text {
            return aw - f.ml - f.mr;
        }
        if self.st(f.n).width.kind == L_VAL {
            return -1; // largura propria
        }
        aw - f.ml - f.mr
    }

    pub(super) fn layout_grid(&mut self, e: NodeId, cx: i32, cy: i32, cw: i32, extent: &mut i32) -> i32 {
        let s = self.st(e);
        let mut it = self.collect_items(e, cx, cy, cw);
        let n = it.len();
        let font = if s.font_size != 0 { s.font_size } else { 16 };
        let measuring = cw >= BIG / 2;
        let gap_c = res(s.gap_col, if measuring { 0 } else { cw });
        let gap_r = res(s.gap_row, if measuring { 0 } else { cw });
        let cols = parse_tracks(s.grid_cols.as_deref(), if measuring { BIG } else { cw }, gap_c, font);
        let hdef = if s.height.kind == L_VAL && s.height.pct == 0 { s.height.px } else { -1 };
        let rows = parse_tracks(s.grid_rows.as_deref(), if hdef >= 0 { hdef } else { BIG }, gap_r, font);
        let (areas, ar_rows, ar_cols) = parse_areas(s.grid_areas.as_deref());
        let ncol_exp = cols.t.len().max(ar_cols);
        let nrow_exp = rows.t.len().max(ar_rows);
        let mut acols = parse_tracks(Some(s.grid_acols.as_deref().unwrap_or("auto")), if measuring { BIG } else { cw }, gap_c, font);
        let mut arows = parse_tracks(Some(s.grid_arows.as_deref().unwrap_or("auto")), BIG, gap_r, font);
        let auto_t = Track { mint: TT::Auto, maxt: TT::Auto, minv: 0, maxv: 0 };
        if acols.t.is_empty() {
            acols.t.push(auto_t);
        }
        if arows.t.is_empty() {
            arows.t.push(auto_t);
        }
        let col_flow = s.grid_flow & 1 != 0;
        let dense = s.grid_flow & 2 != 0;

        // ---- 1) posicao de cada item
        let mut pl = vec![Place::default(); n];
        let mut def_c = vec![false; n];
        let mut def_r = vec![false; n];
        let mut maxc = ncol_exp.max(1);
        let mut maxr = nrow_exp;
        for i in 0..n {
            let (cs0, ce0, rs0, re0) = if it[i].text {
                Default::default()
            } else {
                let is = self.st(it[i].n);
                match is.grid_area.as_deref() {
                    Some(a) if !a.contains('/') => {
                        // grid-area: nome -> as quatro pontas pelo nome
                        let g = parse_line(a);
                        (g.clone(), g.clone(), g.clone(), g)
                    }
                    _ => {
                        let (cs0, mut ce0) = parse_pair(is.grid_cs.as_deref());
                        let (rs0, mut re0) = parse_pair(is.grid_rs.as_deref());
                        if let Some(c) = is.grid_ce.as_deref() {
                            ce0 = parse_line(c);
                        }
                        if let Some(r) = is.grid_re.as_deref() {
                            re0 = parse_line(r);
                        }
                        (cs0, ce0, rs0, re0)
                    }
                }
            };
            let (c0, cspan) = resolve(&cs0, &ce0, &cols, &areas, false, ncol_exp);
            let (r0, rspan) = resolve(&rs0, &re0, &rows, &areas, true, nrow_exp);
            let cspan = cspan.min(GMAX);
            let rspan = rspan.min(1000);
            pl[i].cs = cspan;
            pl[i].rs = rspan;
            if let Some(c) = c0 {
                pl[i].c = c;
                def_c[i] = true;
                maxc = maxc.max(c + cspan);
            } else {
                maxc = maxc.max(cspan);
            }
            if let Some(r) = r0 {
                pl[i].r = r;
                def_r[i] = true;
                maxr = maxr.max(r + rspan);
            }
        }
        maxc = maxc.min(GMAX * 2);
        // fluxo por colunas: troca os eixos so para o posicionamento
        let lanes = if col_flow { maxr.max(1) } else { maxc };
        let mut occ = Occ { cell: Vec::new(), rows: 0, cols: lanes };
        // (linha do fluxo, coluna do fluxo, spans, definidos) na visao do fluxo
        let get = |p: &Place, dr: bool, dc: bool| -> (Option<usize>, Option<usize>, usize, usize) {
            if col_flow {
                (dc.then_some(p.c), dr.then_some(p.r), p.cs, p.rs)
            } else {
                (dr.then_some(p.r), dc.then_some(p.c), p.rs, p.cs)
            }
        };
        let set = |p: &mut Place, rr: usize, cc: usize| {
            if col_flow {
                p.c = rr;
                p.r = cc;
            } else {
                p.r = rr;
                p.c = cc;
            }
        };
        for p in pl.iter_mut() {
            if col_flow {
                p.rs = p.rs.min(lanes);
            } else {
                p.cs = p.cs.min(lanes);
            }
        }
        let mut placed = vec![false; n];
        // a) totalmente definidos
        for i in 0..n {
            let (pr, pc, sr, sc) = get(&pl[i], def_r[i], def_c[i]);
            if let (Some(r), Some(mut c)) = (pr, pc) {
                if c + sc > lanes {
                    c = lanes.saturating_sub(sc);
                    set(&mut pl[i], r, c);
                }
                occ.mark(r, c, sr, sc);
                placed[i] = true;
            }
        }
        // b) linha (do fluxo) definida: primeira coluna livre nela
        for i in 0..n {
            if placed[i] {
                continue;
            }
            let (pr, pc, sr, sc) = get(&pl[i], def_r[i], def_c[i]);
            let (Some(r), None) = (pr, pc) else { continue };
            let mut c = 0;
            while c + sc <= lanes && !occ.free(r, c, sr, sc) {
                c += 1;
            }
            if c + sc > lanes {
                c = 0;
            }
            set(&mut pl[i], r, c);
            occ.mark(r, c, sr, sc);
            placed[i] = true;
        }
        // c) o resto pelo cursor
        let (mut cr, mut cc) = (0usize, 0usize);
        for i in 0..n {
            if placed[i] {
                continue;
            }
            let (_, pc, sr, sc) = get(&pl[i], def_r[i], def_c[i]);
            if dense {
                cr = 0;
                cc = 0;
            }
            if let Some(c) = pc {
                if c < cc {
                    cr += 1;
                }
                let mut guard = 0;
                while !occ.free(cr, c, sr, sc) && guard < 10000 {
                    cr += 1;
                    guard += 1;
                }
                set(&mut pl[i], cr, c);
                cc = c + sc;
                occ.mark(cr, c, sr, sc);
            } else {
                let mut guard = 0;
                loop {
                    if cc + sc > lanes {
                        cc = 0;
                        cr += 1;
                    }
                    if occ.free(cr, cc, sr, sc) || guard > 100000 {
                        break;
                    }
                    cc += 1;
                    guard += 1;
                }
                set(&mut pl[i], cr, cc);
                occ.mark(cr, cc, sr, sc);
                cc += sc;
            }
        }
        let mut ncols = maxc;
        let mut nrows = nrow_exp;
        for p in &pl {
            ncols = ncols.max(p.c + p.cs);
            nrows = nrows.max(p.r + p.rs);
        }
        let ncols = ncols.clamp(1, GMAX * 2);
        let nrows = nrows.max(1);
        for p in pl.iter_mut() {
            p.c = p.c.min(ncols - 1);
            p.cs = p.cs.clamp(1, ncols - p.c);
        }

        // faixas finais: explicitas + implicitas (auto-fit: repeticoes vazias somem)
        let mut ct: Vec<Track> =
            (0..ncols).map(|k| if k < cols.t.len() { cols.t[k] } else { acols.t[(k - cols.t.len()) % acols.t.len()] }).collect();
        let rt: Vec<Track> =
            (0..nrows).map(|k| if k < rows.t.len() { rows.t[k] } else { arows.t[(k - rows.t.len()) % arows.t.len()] }).collect();
        if let (true, Some(from), false) = (cols.autofit, cols.autorep_from, measuring) {
            for k in from..(from + cols.autorep_len).min(ncols) {
                if !pl.iter().any(|p| p.c <= k && k < p.c + p.cs) {
                    ct[k] = Track { mint: TT::Fixed, maxt: TT::Fixed, minv: 0, maxv: 0 };
                }
            }
        }

        // ---- 2) colunas
        let mut csz = init_sizes(&ct);
        for i in 0..n {
            let mut f = it[i].clone();
            // colunas que nao olham o conteudo (fixa, ou minmax(<fixo>, fr)) com largura
            // definida: medir o item (2 layouts da subarvore) nao muda nada -- era o
            // artigo inteiro da Wikipedia medido a cada relayout
            let span = pl[i].c..(pl[i].c + pl[i].cs).min(ct.len());
            let blind = !measuring && ct[span].iter().all(|t| t.mint == TT::Fixed && matches!(t.maxt, TT::Fixed | TT::Fr));
            let stretch = f.text || {
                let is = self.st(f.n);
                let js = if is.justify_self != 255 { is.justify_self } else { s.justify_items };
                js == AI_STRETCH || is.width.kind == L_VAL
            };
            if blind && stretch {
                pl[i].mn = f.ml + f.mr;
                pl[i].mx = pl[i].mn;
                it[i] = f;
                continue;
            }
            self.item_measure(&mut f, &s, e);
            pl[i].mn = f.mn + f.ml + f.mr;
            pl[i].mx = f.mx + f.ml + f.mr;
            if !f.text {
                let w = self.st(f.n).width;
                if w.kind == L_VAL && w.pct == 0 {
                    pl[i].mn = w.px + f.ml + f.mr;
                    pl[i].mx = pl[i].mn;
                }
            }
            if pl[i].cs == 1 {
                size_single(&mut csz, &ct, pl[i].c, pl[i].mn, pl[i].mx);
            }
            it[i] = f;
        }
        for p in &pl {
            if p.cs > 1 {
                // itens que cruzam uma faixa fr nao dimensionam as outras
                // (CSS Grid 11.5): com largura definida a fr fica com a sobra
                let crosses_fr = csz[p.c..(p.c + p.cs).min(csz.len())].iter().any(|z| z.fr != 0);
                if crosses_fr && !measuring {
                    continue;
                }
                size_span(&mut csz, p.c, p.cs, gap_c, p.mn);
            }
        }
        finish_sizes(&mut csz, if measuring { BIG } else { cw }, gap_c, s.justify == JC_START);
        let total_w: i32 = csz.iter().enumerate().map(|(k, z)| z.base + if k > 0 { gap_c } else { 0 }).sum();
        // justify-content: distribui a sobra horizontal
        let (mut off, mut extra_gap) = (0, 0);
        if !measuring && total_w < cw {
            let sp = cw - total_w;
            let nc = ncols as i32;
            match s.justify {
                JC_CENTER => off = sp / 2,
                JC_END => off = sp,
                JC_BETWEEN => extra_gap = if nc > 1 { sp / (nc - 1) } else { 0 },
                JC_AROUND => {
                    extra_gap = sp / nc;
                    off = extra_gap / 2;
                }
                JC_EVENLY => {
                    extra_gap = sp / (nc + 1);
                    off = extra_gap;
                }
                _ => {}
            }
        }
        let mut cx0 = vec![0i32; ncols + 1];
        {
            let mut x = off;
            for k in 0..ncols {
                cx0[k] = x;
                x += csz[k].base + gap_c + extra_gap;
            }
            cx0[ncols] = x - gap_c - extra_gap;
        }
        let area_w = |p: &Place| {
            let lc = p.c + p.cs - 1;
            cx0[lc] + csz[lc].base - cx0[p.c]
        };

        // ---- 3) linhas: altura dos itens com a largura das colunas
        let mut rsz = init_sizes(&rt);
        // em cada linha que segue o conteudo, o item de maior subarvore ganha o layout
        // final direto (sem o layout "a seco" antes -- na Wikipedia, o artigo inteiro);
        // os outros da linha sao medidos a seco como antes
        let mut solo = vec![false; n];
        if !measuring && hdef < 0 && nrows <= 256 && pl.iter().all(|p| p.rs == 1) {
            let mut best: Vec<Option<(usize, usize)>> = vec![None; nrows];
            for i in 0..n {
                let r = pl[i].r.min(nrows - 1);
                let t = rt[r];
                let content = matches!(t.mint, TT::Auto | TT::MinC | TT::MaxC) && matches!(t.maxt, TT::Auto | TT::MinC | TT::MaxC | TT::Fr);
                let f = &it[i];
                if !content || f.text {
                    continue;
                }
                let is = self.st(f.n);
                let js = if is.justify_self != 255 { is.justify_self } else { s.justify_items };
                if js != AI_STRETCH {
                    continue;
                }
                let size = self.subtree_size(f.n, 4096);
                if best[r].is_none_or(|(_, b)| size > b) {
                    best[r] = Some((i, size));
                }
            }
            for (i, _) in best.into_iter().flatten() {
                solo[i] = true;
            }
        }
        for i in 0..n {
            if solo[i] {
                continue;
            }
            let f = it[i].clone();
            let aw = area_w(&pl[i]);
            let w = self.grid_item_width(&f, aw);
            let sv = std::mem::replace(&mut self.on, false);
            let h = self.item_layout(&f, &s, e, 0, 0, aw, w, -1);
            self.on = sv;
            pl[i].h = h + f.mt + f.mb;
            if pl[i].rs == 1 {
                size_single(&mut rsz, &rt, pl[i].r, pl[i].h, pl[i].h);
            }
        }
        for p in &pl {
            if p.rs > 1 {
                size_span(&mut rsz, p.r, p.rs, gap_r, p.h);
            }
        }
        let mut ry0 = vec![0i32; nrows + 1];
        if solo.iter().any(|&z| z) {
            // linhas em ordem; com altura indefinida cada faixa fecha sozinha
            let mut y = 0;
            for k in 0..nrows {
                ry0[k] = y;
                if let Some(i) = (0..n).find(|&i| solo[i] && pl[i].r.min(nrows - 1) == k) {
                    let f = it[i].clone();
                    let p = pl[i];
                    let aw = area_w(&p);
                    let w = self.grid_item_width(&f, aw);
                    let (dl0, pend0) = (self.dl.it.len(), self.pend.len());
                    let h = self.item_layout(&f, &s, e, cx + cx0[p.c], cy + y, aw, w, -1);
                    pl[i].h = h + f.mt + f.mb;
                    size_single(&mut rsz, &rt, k, pl[i].h, pl[i].h);
                    finish_sizes(&mut rsz[k..k + 1], BIG, gap_r, false);
                    // linha mais alta que ele (outro item maior): se o alinhamento muda
                    // a caixa, desfaz e deixa para o layout final normal
                    let al = if f.align != 255 { f.align } else { s.align_items };
                    let grows = al == AI_CENTER || al == AI_END || (al == AI_STRETCH && self.st(f.n).height.kind != L_VAL);
                    if rsz[k].base > pl[i].h && grows {
                        if self.on {
                            self.dl.it.truncate(dl0);
                        }
                        self.pend.truncate(pend0);
                        solo[i] = false;
                    }
                } else {
                    finish_sizes(&mut rsz[k..k + 1], BIG, gap_r, false);
                }
                y += rsz[k].base + gap_r;
            }
            ry0[nrows] = y - gap_r;
        } else {
            finish_sizes(&mut rsz, if hdef >= 0 { hdef } else { BIG }, gap_r, hdef >= 0);
            let mut y = 0;
            for k in 0..nrows {
                ry0[k] = y;
                y += rsz[k].base + gap_r;
            }
            ry0[nrows] = y - gap_r;
        }

        // ---- 4) layout final em cada area
        for i in 0..n {
            if solo[i] {
                continue; // ja feito acima
            }
            let f = it[i].clone();
            let p = pl[i];
            let lr = (p.r + p.rs - 1).min(nrows - 1);
            let ax = cx + cx0[p.c];
            let aw = area_w(&p);
            let ay = cy + ry0[p.r.min(nrows - 1)];
            let ah = ry0[lr] + rsz[lr].base - ry0[p.r.min(nrows - 1)];
            let fs = if f.text { None } else { Some(self.st(f.n)) };
            let js = match &fs {
                None => AI_STRETCH,
                Some(is) => {
                    if is.justify_self != 255 {
                        is.justify_self
                    } else {
                        s.justify_items
                    }
                }
            };
            let al = if f.align != 255 { f.align } else { s.align_items };
            let mut w = self.grid_item_width(&f, aw);
            if js != AI_STRETCH && fs.as_ref().is_some_and(|is| is.width.kind != L_VAL) {
                w = (p.mx - f.ml - f.mr).min(aw - f.ml - f.mr);
            }
            let mut x = ax;
            let ow = w + f.ml + f.mr;
            if js == AI_CENTER {
                x += (aw - ow) / 2;
            } else if js == AI_END {
                x += aw - ow;
            }
            let ih = p.h - f.mt - f.mb;
            let fh = if al == AI_STRETCH && fs.as_ref().is_some_and(|is| is.height.kind != L_VAL) { ah - f.mt - f.mb } else { -1 };
            let mut y = ay;
            if al == AI_CENTER {
                y += (ah - ih - f.mt - f.mb) / 2;
            } else if al == AI_END {
                y += ah - ih - f.mt - f.mb;
            }
            self.item_layout(&f, &s, e, x, y, aw, w, fh);
        }
        *extent = (*extent).max(cx0[ncols]);
        ry0[nrows]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tracks() {
        let ax = parse_tracks(Some("[a] 100px repeat(2, 1fr) minmax(50px, auto) [b]"), 1000, 0, 16);
        assert_eq!(ax.t.len(), 4);
        assert_eq!(ax.t[0].minv, 100);
        assert_eq!(ax.t[1].maxt, TT::Fr);
        assert_eq!(ax.names, vec![("a".into(), 0), ("b".into(), 4)]);
        let af = parse_tracks(Some("repeat(auto-fill, minmax(200px, 1fr))"), 1000, 10, 16);
        assert_eq!(af.t.len(), 4);
        let (areas, r, c) = parse_areas(Some("\"h h\" \"s m\""));
        assert_eq!((areas.len(), r, c), (3, 2, 2));
        assert_eq!(size_val("calc(50% - 10px)", 200, 16), (TT::Fixed, 90));
    }
}
