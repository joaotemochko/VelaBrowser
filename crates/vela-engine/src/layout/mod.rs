//! Caixas CSS -> display list (porte de layout.c).
//!
//! Um passo recursivo sobre o DOM ja estilizado. Cada caixa de bloco recebe
//! a largura do bloco que a contem e devolve a sua altura; o conteudo inline
//! vira linhas (`Lb`). Larguras "encolher para caber" (inline-block, floats,
//! celulas, itens flex) usam medidas min/max-content, obtidas rodando o mesmo
//! layout sem emitir nada (`on == false`) com largura 0 e "infinita", com
//! cache por nodo.
//!
//! Floats: cada contexto de formatacao de bloco guarda os floats ja
//! colocados; cada linha pergunta a faixa livre na sua altura. Nas medidas
//! min/max-content os floats contam como inline-blocks.

mod grid;

use crate::css::*;
use crate::dom::{Doc, NodeId, NF_PSEUDO, NONE, N_ELEM, N_TEXT};
use crate::gfx::mix;
use crate::paint::*;
use crate::text::font::{self, FontId};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

pub const BIG: i32 = 100000;
const NOBASE: i32 = -0x7FFF_FFFF;

static MGEN: AtomicU32 = AtomicU32::new(1);
static LGEN: AtomicU32 = AtomicU32::new(1);

#[derive(Clone, Copy, Default)]
struct Out {
    w: i32,
    h: i32,
    extent: i32,
    /// linha de base da ultima linha (da borda da margem), -1 sem linhas
    base: i32,
    /// margens efetivas (ja colapsadas com as dos filhos) incluidas em `h`
    mt: i32,
    mb: i32,
    /// margem inferior como par (positiva, negativa) para colapsar com a
    /// proxima irma
    mbc: (i32, i32),
}

/// Margem como par (maior positiva, menor negativa): margens adjacentes
/// colapsam em max(positivas) + min(negativas) (CSS 2.1 8.3.1).
fn msplit(m: i32) -> (i32, i32) {
    if m >= 0 {
        (m, 0)
    } else {
        (0, m)
    }
}
fn mjoin(a: (i32, i32), b: (i32, i32)) -> (i32, i32) {
    (a.0.max(b.0), a.1.min(b.1))
}

#[derive(Clone, Copy)]
struct Flt {
    x0: i32,
    x1: i32,
    y0: i32,
    y1: i32,
    side: u8,
}
#[derive(Default)]
struct FCtx {
    f: Vec<Flt>,
    last_top: i32,
}

#[derive(Clone, Copy)]
struct Pend {
    n: NodeId,
    sx: i32,
    sy: i32,
}
#[derive(Clone, Copy, Default)]
struct Cb {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

/// Item de flex/grid.
#[derive(Clone, Default)]
pub(crate) struct FItem {
    n: NodeId,
    text: bool,
    basis: i32,
    mn: i32,
    mx: i32,
    maxw: i32,
    w: i32,
    h: i32,
    ml: i32,
    mr: i32,
    mt: i32,
    mb: i32,
    grow: i32,
    shrink: i32,
    ml_auto: bool,
    mr_auto: bool,
    mt_auto: bool,
    mb_auto: bool,
    align: u8,
    order: i32,
    /// largura fixa: o min automatico (min-content do conteudo) so e medido se a linha encolher
    cmin_pending: bool,
}

#[derive(Clone)]
struct Frag {
    atomic: bool,
    ul: bool,
    st: bool,
    x: i32,
    w: i32,
    asc: i32,
    desc: i32,
    fasc: i32,
    shift: i32,
    ls: i32,
    font: FontId,
    s: String,
    color: u32,
    node: NodeId,
    bg: NodeId,
    aw: i32,
}

struct Lb {
    x0: i32,
    y: i32,
    w: i32,
    x: i32,
    f: Vec<Frag>,
    maxw: i32,
    space: bool,
    align: u8,
    sasc: i32,
    sdesc: i32,
    lines: i32,
    indent: i32,
    bgnode: NodeId,
    bs: Rc<Style>,
    l: i32,
    r: i32,
    band_ok: bool,
    defer: Vec<NodeId>,
    /// fracao (1/64 px) que a posicao real do texto esta a frente de `x`;
    /// so vale enquanto `x == carry_x` (algo mais mexeu em x -> zera)
    carry: i32,
    carry_x: i32,
    /// -webkit-line-clamp e o y do fim da ultima linha visivel
    clamp: i32,
    clamp_y: i32,
    /// deslocamento vertical herdado de <sup>/<sub> ancestrais (vale para os descendentes)
    vshift: i32,
}

/// Resolve os comprimentos flexiveis de uma linha (CSS Flexbox 9.7): parte da
/// base, congela quem viola min/max e redistribui; o resto em px vai somado.
fn resolve_flex(it: &mut [FItem], cw: i32, gap: i32) {
    let k = it.len();
    if k == 0 {
        return;
    }
    let hyp = |f: &FItem| f.basis.min(f.maxw).max(f.mn);
    let fixed: i32 = it.iter().map(|f| f.ml + f.mr).sum::<i32>() + gap * (k as i32 - 1);
    let outer: i32 = fixed + it.iter().map(hyp).sum::<i32>();
    let mut t: Vec<i32> = it.iter().map(hyp).collect();
    if cw >= BIG / 2 || outer == cw {
        for (f, &w) in it.iter_mut().zip(&t) {
            f.w = w;
        }
        return;
    }
    let growing = outer < cw;
    let factor = |f: &FItem| if growing { f.grow } else { f.shrink };
    let mut frozen: Vec<bool> =
        it.iter().map(|f| factor(f) == 0 || (growing && f.basis > hyp(f)) || (!growing && f.basis < hyp(f))).collect();
    for _ in 0..=k {
        if frozen.iter().all(|&z| z) {
            break;
        }
        let mut free = cw - fixed;
        for i in 0..k {
            free -= if frozen[i] { t[i] } else { it[i].basis };
        }
        let sumf: i64 = (0..k).filter(|&i| !frozen[i]).map(|i| factor(&it[i]) as i64).sum();
        let mut free = free as i64;
        if sumf < 100 {
            free = free * sumf / 100; // fatores fracionarios nao usam todo o espaco
        }
        // pesos: grow, ou shrink * base
        let wt = |f: &FItem| if growing { f.grow as i64 } else { f.shrink as i64 * f.basis.max(0) as i64 };
        let tot: i64 = (0..k).filter(|&i| !frozen[i]).map(|i| wt(&it[i])).sum();
        let (mut acc, mut prev) = (0i64, 0i64);
        for i in 0..k {
            if frozen[i] {
                continue;
            }
            acc += wt(&it[i]);
            let cur = if tot > 0 { free * acc / tot } else { 0 };
            t[i] = it[i].basis + (cur - prev) as i32;
            prev = cur;
        }
        let mut viol = 0i64;
        let mut v = vec![0i32; k];
        for i in 0..k {
            if frozen[i] {
                continue;
            }
            let c = t[i].min(it[i].maxw).max(it[i].mn);
            v[i] = c - t[i];
            viol += v[i] as i64;
            t[i] = c;
        }
        for i in 0..k {
            if !frozen[i] && (viol == 0 || (viol > 0 && v[i] > 0) || (viol < 0 && v[i] < 0)) {
                frozen[i] = true;
            }
        }
    }
    for (f, &w) in it.iter_mut().zip(&t) {
        f.w = w;
    }
}

/// deslocamento de vertical-align: sub/super (positivo = para baixo)
fn va_shift(s: &Style) -> i32 {
    if s.valign == VA_SUB {
        s.font_size / 3
    } else if s.valign == VA_SUPER {
        -(s.font_size / 2)
    } else {
        0
    }
}

fn res(l: Len, base: i32) -> i32 {
    if l.kind == L_VAL {
        l.res(base)
    } else {
        0
    }
}
fn sfont(s: &Style) -> FontId {
    let px = if s.mono { s.font_size * 7 / 8 } else { s.font_size };
    font::get(s.fam, s.ffb, s.weight as i32, s.italic, px)
}
fn line_h(s: &Style, f: FontId) -> i32 {
    if s.line_height > 0 {
        return s.line_height;
    }
    if s.line_height < 0 {
        return s.font_size * (-s.line_height) / 100;
    }
    font::ascent(f) + font::descent(f) + font::line_gap(f)
}
fn is_blocklevel(s: &Style) -> bool {
    matches!(s.display, D_BLOCK | D_LIST_ITEM | D_FLEX | D_GRID | D_TABLE | D_ROW_GROUP | D_ROW | D_CELL | D_CAPTION)
}
fn is_replaced_tag(t: &str) -> bool {
    matches!(t, "img" | "input" | "iframe" | "select" | "svg" | "textarea" | "video" | "canvas" | "embed" | "object" | "audio")
}
fn upper_cp(c: char) -> char {
    c.to_uppercase().next().unwrap_or(c)
}
fn lower_cp(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}
/// text-transform
fn transform(st: &Style, s: &str) -> String {
    if !st.upper && !st.lower && !st.capitalize {
        return s.to_string();
    }
    s.chars()
        .enumerate()
        .map(|(i, c)| {
            if st.upper || (st.capitalize && i == 0) {
                upper_cp(c)
            } else if st.lower {
                lower_cp(c)
            } else {
                c
            }
        })
        .collect()
}
fn all_ws(s: &str) -> bool {
    s.bytes().all(crate::util::is_ws)
}

pub(crate) struct Layout<'a> {
    d: &'a mut Doc,
    dl: DList,
    /// false = so medindo
    on: bool,
    mgen: u32,
    lgen: u32,
    vw: i32,
    vh: i32,
    fixed_depth: i32,
    hide_depth: i32,
    g_base: i32,
    fc: Option<FCtx>,
    intrinsic: i32,
    pend: Vec<Pend>,
    cb: Cb,
}

impl<'a> Layout<'a> {
    // ------------------------------------------------------------ arvore
    fn st(&self, n: NodeId) -> Rc<Style> {
        self.d.n(n).cs.clone().unwrap_or_else(|| Rc::new(Style::initial()))
    }
    fn has_cs(&self, n: NodeId) -> bool {
        self.d.n(n).cs.is_some()
    }
    fn kfirst(&self, e: NodeId) -> NodeId {
        let n = self.d.n(e);
        if n.pse[0] != NONE {
            n.pse[0]
        } else if n.first != NONE {
            n.first
        } else {
            n.pse[1]
        }
    }
    fn knext(&self, c: NodeId) -> NodeId {
        let n = self.d.n(c);
        let p = n.parent;
        if n.flags & NF_PSEUDO != 0 {
            let pn = self.d.n(p);
            if c == pn.pse[0] {
                return if pn.first != NONE { pn.first } else { pn.pse[1] };
            }
            return NONE;
        }
        if n.next != NONE {
            n.next
        } else if p != NONE {
            self.d.n(p).pse[1]
        } else {
            NONE
        }
    }
    fn kids(&self, e: NodeId) -> Vec<NodeId> {
        let mut v = Vec::new();
        let mut c = self.kfirst(e);
        while c != NONE {
            v.push(c);
            c = self.knext(c);
        }
        v
    }
    fn is_replaced(&self, e: NodeId) -> bool {
        let n = self.d.n(e);
        n.typ == N_ELEM && is_replaced_tag(n.tag)
    }
    fn input_type(&self, e: NodeId) -> String {
        self.d.attr(e, "type").unwrap_or("text").to_ascii_lowercase()
    }
    fn input_is_button(&self, e: NodeId) -> bool {
        matches!(self.input_type(e).as_str(), "submit" | "button" | "reset" | "image")
    }
    fn input_label(&self, e: NodeId) -> String {
        if let Some(v) = self.d.attr(e, "value") {
            return v.to_string();
        }
        match self.input_type(e).as_str() {
            "reset" => "Limpar".into(),
            "submit" => "Enviar".into(),
            _ => String::new(),
        }
    }
    fn attr_px(&self, e: NodeId, name: &str) -> i32 {
        match self.d.attr(e, name) {
            Some(v) if !v.is_empty() && !v.ends_with('%') => crate::util::atoi(v),
            _ => -1,
        }
    }

    // ---------------------------------------------------------- floats
    fn fc_band(&self, y: i32, h: i32, l0: i32, r0: i32) -> (i32, i32) {
        let (mut l, mut r) = (l0, r0);
        let Some(fc) = &self.fc else { return (l, r) };
        let h = h.max(1);
        for f in &fc.f {
            if f.y0 >= y + h || f.y1 <= y {
                continue;
            }
            if f.side == 1 {
                l = l.max(f.x1);
            } else {
                r = r.min(f.x0);
            }
        }
        (l, r)
    }
    fn fc_below(&self, y: i32, h: i32) -> i32 {
        let Some(fc) = &self.fc else { return y };
        let h = h.max(1);
        let mut best = -1;
        for f in &fc.f {
            if f.y0 >= y + h || f.y1 <= y {
                continue;
            }
            if best < 0 || f.y1 < best {
                best = f.y1;
            }
        }
        if best < 0 {
            y
        } else {
            best
        }
    }
    fn fc_clear(&self, side: u8, mut y: i32) -> i32 {
        if let Some(fc) = &self.fc {
            for f in &fc.f {
                if f.side & side != 0 && f.y1 > y {
                    y = f.y1;
                }
            }
        }
        y
    }
    fn fc_n(&self) -> usize {
        self.fc.as_ref().map(|f| f.f.len()).unwrap_or(0)
    }
    fn fc_place(&mut self, side: u8, w: i32, h: i32, mut y: i32, l0: i32, r0: i32) -> (i32, i32) {
        let lt = self.fc.as_ref().map(|f| f.last_top).unwrap_or(0);
        if y < lt {
            y = lt;
        }
        let (mut l, mut r) = (l0, r0);
        for _ in 0..256 {
            (l, r) = self.fc_band(y, h, l0, r0);
            if r - l >= w || (l == l0 && r == r0) {
                break;
            }
            let ny = self.fc_below(y, h);
            if ny <= y {
                break;
            }
            y = ny;
        }
        if let Some(fc) = &mut self.fc {
            fc.last_top = y;
        }
        (if side == 1 { l } else { r - w }, y)
    }
    fn fc_add(&mut self, side: u8, x0: i32, y0: i32, x1: i32, y1: i32) {
        if let Some(fc) = &mut self.fc {
            fc.f.push(Flt { x0, x1, y0, y1, side });
        }
    }
    /// a caixa cria um contexto de formatacao de bloco proprio?
    fn makes_bfc(&self, e: NodeId) -> bool {
        let s = self.st(e);
        if s.flow_root != 0 || s.floating != 0 || s.position == POS_ABSOLUTE || s.position == POS_FIXED || s.overflow_hidden {
            return true;
        }
        if s.display != D_BLOCK && s.display != D_LIST_ITEM {
            return true;
        }
        let p = self.d.n(e).parent;
        if p == NONE || self.d.n(p).typ != N_ELEM || !self.has_cs(p) {
            return true;
        }
        matches!(self.st(p).display, D_FLEX | D_INLINE_FLEX | D_GRID | D_INLINE_GRID)
    }

    // ------------------------------------------- colapso de margens
    /// bloco de fluxo cuja margem de cima colapsa com a do primeiro filho
    fn collapses_top(&self, e: NodeId) -> bool {
        let s = self.st(e);
        matches!(s.display, D_BLOCK | D_LIST_ITEM)
            && !self.is_replaced(e)
            && !self.makes_bfc(e)
            && s.border_w[0] == 0
            && (s.padding[0].px == 0 && s.padding[0].pct == 0)
    }
    /// ... e a de baixo com a do ultimo filho (altura automatica)
    fn collapses_bottom(&self, e: NodeId) -> bool {
        let s = self.st(e);
        matches!(s.display, D_BLOCK | D_LIST_ITEM)
            && !self.is_replaced(e)
            && !self.makes_bfc(e)
            && s.border_w[2] == 0
            && (s.padding[2].px == 0 && s.padding[2].pct == 0)
            && s.height.kind != L_VAL
            && !(s.min_h.kind == L_VAL && (s.min_h.px > 0 || s.min_h.pct > 0))
    }
    /// bloco vazio: as margens de cima e de baixo colapsam entre si
    fn empty_block(&self, e: NodeId, depth: u32) -> bool {
        if depth > 32 || !self.collapses_top(e) || !self.collapses_bottom(e) {
            return false;
        }
        let s = self.st(e);
        if s.display == D_LIST_ITEM || (s.min_h.kind == L_VAL && s.min_h.px > 0) {
            return false;
        }
        let pre = s.white_space == WS_PRE || s.white_space == WS_PRE_WRAP;
        for c in self.kids(e) {
            let nd = self.d.n(c);
            if nd.typ == N_TEXT {
                if pre || !all_ws(&nd.text) {
                    return false;
                }
                continue;
            }
            if nd.typ != N_ELEM || !self.has_cs(c) {
                continue;
            }
            let cs = self.st(c);
            if cs.hidden_clip || cs.position == POS_ABSOLUTE || cs.position == POS_FIXED {
                continue;
            }
            if !self.empty_block(c, depth + 1) {
                return false;
            }
        }
        true
    }
    /// margem de cima efetiva de `e` (a propria + as dos primeiros filhos
    /// que colapsam com ela)
    fn top_chain(&self, e: NodeId, cbw: i32, depth: u32) -> (i32, i32) {
        let s = self.st(e);
        let own = msplit(res(s.margin[0], cbw));
        if depth > 32 || !self.collapses_top(e) {
            return own;
        }
        let hpad = res(s.padding[1], cbw).max(0) + res(s.padding[3], cbw).max(0) + s.border_w[1] + s.border_w[3];
        let cw = if s.width.kind == L_VAL && s.width.pct == 0 {
            s.width.px - if s.box_border { hpad } else { 0 }
        } else {
            cbw - res(s.margin[1], cbw) - res(s.margin[3], cbw) - hpad
        };
        mjoin(own, self.first_chain(e, cw, depth))
    }
    /// margens dos primeiros filhos de bloco que atravessam o topo de `e`
    /// (para no primeiro texto/inline, folga, ou bloco com conteudo)
    fn first_chain(&self, e: NodeId, cw: i32, depth: u32) -> (i32, i32) {
        let s = self.st(e);
        let pre = s.white_space == WS_PRE || s.white_space == WS_PRE_WRAP;
        let mut acc = (0, 0);
        for c in self.kids(e) {
            let nd = self.d.n(c);
            if nd.typ == N_TEXT {
                if pre || !all_ws(&nd.text) {
                    break;
                }
                continue;
            }
            if nd.typ != N_ELEM || !self.has_cs(c) {
                continue;
            }
            let cs = self.st(c);
            if cs.hidden_clip || cs.position == POS_ABSOLUTE || cs.position == POS_FIXED {
                continue;
            }
            if cs.floating != 0 {
                continue;
            }
            if !is_blocklevel(&cs) || cs.clear != 0 {
                break;
            }
            acc = mjoin(acc, self.top_chain(c, cw, depth + 1));
            if self.empty_block(c, depth + 1) {
                acc = mjoin(acc, msplit(res(cs.margin[2], cw)));
                continue;
            }
            break;
        }
        acc
    }

    // ---------------------------------------------------- display list
    fn item(&self, kind: u8) -> DItem {
        DItem { kind, alpha: 255, fixed: self.fixed_depth > 0, ..Default::default() }
    }
    fn push(&mut self, d: DItem) -> Option<usize> {
        if !self.on {
            return None;
        }
        if self.hide_depth > 0 && d.kind != DL_HIT && d.kind != DL_CLIP && d.kind != DL_UNCLIP {
            return None;
        }
        self.dl.it.push(d);
        Some(self.dl.it.len() - 1)
    }
    fn mark(&self) -> usize {
        if self.on {
            self.dl.it.len()
        } else {
            0
        }
    }
    fn dl_shift(&mut self, from: usize, dx: i32, dy: i32) {
        if !self.on || (dx == 0 && dy == 0) {
            return;
        }
        let lgen = self.lgen;
        for i in from..self.dl.it.len() {
            let (kind, node) = {
                let d = &mut self.dl.it[i];
                d.x += dx;
                d.y += dy;
                (d.kind, d.node)
            };
            if kind == DL_HIT && node != NONE && self.d.n(node).lgen == lgen {
                let n = self.d.nm(node);
                n.bx += dx;
                n.by += dy;
            }
        }
    }
    fn node_box(&mut self, n: NodeId, x: i32, y: i32, w: i32, h: i32) {
        if !self.on || n == NONE {
            return;
        }
        let lgen = self.lgen;
        let nd = self.d.nm(n);
        if nd.lgen != lgen {
            nd.lgen = lgen;
            nd.bx = x;
            nd.by = y;
            nd.bw = w;
            nd.bh = h;
            return;
        }
        let x1 = (nd.bx + nd.bw).max(x + w);
        let y1 = (nd.by + nd.bh).max(y + h);
        nd.bx = nd.bx.min(x);
        nd.by = nd.by.min(y);
        nd.bw = x1 - nd.bx;
        nd.bh = y1 - nd.by;
    }
    fn emit_text(&mut self, x: i32, y: i32, f: FontId, s: &str, color: u32, node: NodeId) {
        if !self.on {
            return;
        }
        let mut d = self.item(DL_TEXT);
        d.x = x;
        d.y = y;
        d.w = font::width(f, s);
        d.h = font::ascent(f) + font::descent(f);
        d.font = f;
        d.s = s.to_string();
        d.color = color;
        d.node = node;
        self.push(d);
    }

    // ------------------------------------------------------- tamanhos
    /// altura definida do bloco de conteudo de `e` (para height: N%), ou -1
    fn definite_h(&self, e: NodeId, depth: i32) -> i32 {
        if e == NONE || self.d.n(e).typ != N_ELEM || !self.has_cs(e) || depth > 32 {
            return -1;
        }
        let nd = self.d.n(e);
        if nd.defh_gen == self.lgen {
            return nd.defh;
        }
        let s = self.st(e);
        let pv = |l: Len| if l.kind == L_VAL && l.pct == 0 { l.px } else { 0 };
        let vpad = s.border_w[0] + s.border_w[2] + pv(s.padding[0]) + pv(s.padding[2]);
        let bb = if s.box_border { vpad } else { 0 };
        let mut h = -1;
        let is_html = self.d.is(e, "html") || nd.parent == NONE;
        if s.height.kind == L_VAL && s.height.pct == 0 {
            h = s.height.px - bb;
        } else if s.height.kind == L_VAL {
            let ph = if is_html { self.vh } else { self.definite_h(nd.parent, depth + 1) };
            if ph >= 0 {
                h = s.height.res(ph) - bb;
            }
        } else if s.position == POS_ABSOLUTE || s.position == POS_FIXED {
            if s.inset[0].kind == L_VAL && s.inset[2].kind == L_VAL {
                let ph = if s.position == POS_FIXED { self.vh } else { self.definite_h(nd.parent, depth + 1) };
                if ph >= 0 {
                    h = ph - s.inset[0].res(ph) - s.inset[2].res(ph) - vpad;
                }
            }
        } else if self.d.is(e, "html") {
            h = self.vh;
        }
        if h < 0 {
            -1
        } else {
            h
        }
    }

    fn replaced_size(&mut self, e: NodeId, cbw: i32) -> (i32, i32) {
        let s = self.st(e);
        let f = sfont(&s);
        let lh = line_h(&s, f);
        let mut cw = if s.width.kind == L_VAL { s.width.res(cbw) } else { -1 };
        let mut ch = if s.height.kind == L_VAL && s.height.pct == 0 { s.height.px } else { -1 };
        if s.height.kind == L_VAL && s.height.pct != 0 {
            let ph = self.definite_h(self.d.n(e).parent, 0);
            if ph >= 0 {
                ch = s.height.res(ph);
            }
        }
        let hpad = res(s.padding[1], cbw) + res(s.padding[3], cbw) + s.border_w[1] + s.border_w[3];
        let vpad = res(s.padding[0], cbw) + res(s.padding[2], cbw) + s.border_w[0] + s.border_w[2];
        if s.box_border {
            if cw >= 0 {
                cw -= hpad;
            }
            if ch >= 0 {
                ch -= vpad;
            }
            if cw < 0 && s.width.kind == L_VAL {
                cw = 0;
            }
        }
        let t = self.d.tag(e);
        let img = self.d.n(e).img.clone();
        let isz = img.as_ref().filter(|i| i.ready()).map(|i| i.size()).unwrap_or((0, 0));
        if t == "img" || (t == "input" && self.input_type(e) == "image") {
            let (iw, ih) = isz;
            if cw < 0 {
                cw = self.attr_px(e, "width");
            }
            if ch < 0 {
                ch = self.attr_px(e, "height");
            }
            if s.aspect != 0 && (cw >= 0) != (ch >= 0) {
                if cw >= 0 {
                    ch = (cw as i64 * 1000 / s.aspect as i64) as i32;
                } else {
                    cw = (ch as i64 * s.aspect as i64 / 1000) as i32;
                }
            }
            let alt = self.d.attr(e, "alt").unwrap_or("").to_string();
            if cw < 0 && ch < 0 {
                if iw != 0 {
                    cw = iw;
                    ch = ih;
                } else if !alt.is_empty() {
                    cw = font::width(f, &alt) + 4;
                    ch = lh;
                } else {
                    cw = 0;
                    ch = 0;
                }
            } else if cw < 0 {
                cw = if iw != 0 && ih != 0 { ch * iw / ih } else { ch };
            } else if ch < 0 {
                ch = if iw != 0 {
                    cw * ih / iw
                } else if !alt.is_empty() {
                    lh
                } else {
                    0
                };
            }
        } else if t == "input" {
            let ty = self.input_type(e);
            if ty == "checkbox" || ty == "radio" {
                if cw < 0 {
                    cw = 13;
                }
                if ch < 0 {
                    ch = 13;
                }
            } else if self.input_is_button(e) {
                let l = self.input_label(e);
                if cw < 0 {
                    cw = font::width(f, &l);
                }
                if ch < 0 {
                    ch = lh;
                }
            } else {
                let sz = self.attr_px(e, "size");
                if cw < 0 {
                    cw = if sz > 0 { sz * font::px(f) / 2 + 8 } else { font::px(f) * 11 };
                }
                if ch < 0 {
                    ch = lh;
                }
            }
        } else if t == "select" {
            let mut mw = 40;
            let mut o = self.d.n(e).first;
            while o != NONE {
                if self.d.is(o, "option") {
                    let txt = self.d.text_of(o);
                    mw = mw.max(font::width(f, &txt));
                }
                o = self.d.next_in_tree(o, e);
            }
            if cw < 0 {
                cw = mw + 22;
            }
            if ch < 0 {
                ch = lh;
            }
        } else if t == "textarea" {
            let (cols, rows) = (self.attr_px(e, "cols"), self.attr_px(e, "rows"));
            if cw < 0 {
                cw = if cols > 0 { cols } else { 20 } * font::px(f) / 2;
            }
            if ch < 0 {
                ch = if rows > 0 { rows } else { 2 } * lh;
            }
        } else if t == "svg" {
            if cw < 0 {
                cw = self.attr_px(e, "width");
            }
            if ch < 0 {
                ch = self.attr_px(e, "height");
            }
            if cw < 0 && ch < 0 && isz.0 > 0 {
                cw = isz.0;
                ch = isz.1;
            }
            let (mut vw, mut vh) = (0, 0);
            if let Some(vb) = self.d.attr(e, "viewbox") {
                let v: Vec<f64> = vb.split([' ', ',']).filter(|x| !x.is_empty()).map(|x| crate::util::strtod(x).0).collect();
                if v.len() >= 4 {
                    vw = v[2] as i32;
                    vh = v[3] as i32;
                }
            }
            if cw < 0 && ch < 0 {
                cw = 0;
                ch = 0;
            } else if cw < 0 {
                cw = if vw != 0 && vh != 0 { ch * vw / vh } else { ch };
            } else if ch < 0 {
                ch = if vw != 0 && vh != 0 { cw * vh / vw } else { cw };
            }
        } else {
            if cw < 0 {
                cw = self.attr_px(e, "width");
            }
            if ch < 0 {
                ch = self.attr_px(e, "height");
            }
            if cw < 0 {
                cw = 300;
            }
            if ch < 0 {
                ch = if t == "audio" { 32 } else { 150 };
            }
        }
        // max-width: 100% e companhia, mantendo a proporcao
        if s.max_w.kind == L_VAL && cbw < BIG / 2 {
            let m = s.max_w.res(cbw) - if s.box_border { hpad } else { 0 };
            if m >= 0 && cw > m {
                if s.height.kind != L_VAL && cw != 0 {
                    ch = ch * m / cw;
                }
                cw = m;
            }
        }
        (cw.max(0), ch.max(0))
    }

    /// conteudo de controles e imagens
    fn emit_replaced(&mut self, e: NodeId, cx: i32, cy: i32, cw: i32, ch: i32) {
        if !self.on {
            return;
        }
        let s = self.st(e);
        let f = sfont(&s);
        let asc = font::ascent(f);
        let fh = asc + font::descent(f);
        let ty = cy + (ch - fh) / 2;
        let t = self.d.tag(e);
        let mut col = s.color;
        if !s.visibility {
            return;
        }
        let img = self.d.n(e).img.clone().filter(|i| i.ready());
        if t == "svg" {
            if let Some(im) = img {
                if cw > 0 && ch > 0 {
                    let mut d = self.item(DL_IMAGE);
                    (d.x, d.y, d.w, d.h, d.node, d.alpha) = (cx, cy, cw, ch, e, s.opacity as u8);
                    d.img = Some(im);
                    self.push(d);
                }
            }
            return;
        }
        if t == "img" || (t == "input" && self.input_type(e) == "image") {
            if let Some(im) = img {
                let mut d = self.item(DL_IMAGE);
                (d.x, d.y, d.w, d.h, d.node, d.alpha) = (cx, cy, cw, ch, e, s.opacity as u8);
                let (iw, ih) = im.size();
                d.img = Some(im);
                if s.object_fit == 1 {
                    d.radius = 1; // cover: recorta no centro
                } else if s.object_fit >= 2 && iw > 0 && ih > 0 && cw > 0 && ch > 0 {
                    // contain / none / scale-down: imagem inteira, centrada
                    let (mut w, mut h) = (iw as i64, ih as i64);
                    let fit = s.object_fit == 2 || (s.object_fit == 4 && (iw > cw || ih > ch));
                    if fit {
                        if (cw as i64) * (ih as i64) < (ch as i64) * (iw as i64) {
                            w = cw as i64;
                            h = ih as i64 * cw as i64 / iw as i64;
                        } else {
                            h = ch as i64;
                            w = iw as i64 * ch as i64 / ih as i64;
                        }
                    }
                    let (w, h) = (w.min(cw as i64) as i32, h.min(ch as i64) as i32);
                    d.x = cx + (cw - w) / 2;
                    d.y = cy + (ch - h) / 2;
                    d.w = w;
                    d.h = h;
                }
                self.push(d);
            } else {
                let alt = self.d.attr(e, "alt").unwrap_or("").to_string();
                if !alt.is_empty() {
                    self.emit_text(cx + 2, ty, f, &alt, 0xFF808080, e);
                } else if cw > 8 && ch > 8 {
                    let mut d = self.item(DL_BORDER);
                    (d.x, d.y, d.w, d.h) = (cx, cy, cw, ch);
                    d.bw = [1; 4];
                    d.bc = [0xFFD0D0D8; 4];
                    self.push(d);
                }
            }
            return;
        }
        if t == "input" {
            let ty2 = self.input_type(e);
            if ty2 == "checkbox" || ty2 == "radio" {
                let nd = self.d.n(e);
                if nd.is_checked() {
                    let mut d = self.item(DL_RECT);
                    (d.x, d.y, d.w, d.h, d.color) = (cx + 3, cy + 3, cw - 6, ch - 6, 0xFF1A73E8);
                    d.radius = if ty2 == "radio" { ((cw - 6).min(ch - 6) / 2).max(1) as i16 } else { 1 };
                    self.push(d);
                }
                return;
            }
            let mut pw = false;
            let txt: String = if self.input_is_button(e) {
                self.input_label(e)
            } else {
                let nd = self.d.n(e);
                let v = nd.value.clone().or_else(|| nd.attr("value").map(String::from)).unwrap_or_default();
                if v.is_empty() {
                    col = 0xFF8A8A90;
                    nd.attr("placeholder").unwrap_or("").to_string()
                } else {
                    pw = ty2 == "password";
                    v
                }
            };
            if !txt.is_empty() {
                if pw {
                    let dots: String = std::iter::repeat_n('\u{2022}', txt.chars().count().min(64)).collect();
                    self.emit_text(cx, ty, f, &dots, col, e);
                } else {
                    let tw = font::width(f, &txt);
                    let tx = if self.input_is_button(e) { cx + (cw - tw) / 2 } else { cx };
                    let mut c = self.item(DL_CLIP);
                    (c.x, c.y, c.w, c.h) = (cx, cy, cw, ch);
                    self.push(c);
                    self.emit_text(tx, ty, f, &txt, col, e);
                    let u = self.item(DL_UNCLIP);
                    self.push(u);
                }
            }
            if self.d.focus == e {
                let v = self.d.n(e).value.clone().unwrap_or_default();
                let mut d = self.item(DL_CARET);
                (d.x, d.y, d.w, d.h, d.color) = (cx + font::width(f, &v), ty, 1, fh, 0xFF1A73E8);
                self.push(d);
            }
            return;
        }
        if t == "select" {
            let (mut sel, mut first) = (NONE, NONE);
            let mut o = self.d.n(e).first;
            while o != NONE {
                if self.d.is(o, "option") {
                    if first == NONE {
                        first = o;
                    }
                    if self.d.attr(o, "selected").is_some() || self.d.n(o).checked {
                        sel = o;
                        break;
                    }
                }
                o = self.d.next_in_tree(o, e);
            }
            if sel == NONE {
                sel = first;
            }
            if sel != NONE {
                let txt = self.d.text_of(sel);
                if !txt.is_empty() {
                    self.emit_text(cx, ty, f, txt.trim(), col, e);
                }
            }
            let arrow = "\u{25BE}";
            self.emit_text(cx + cw - font::width(f, arrow), ty, f, arrow, col, e);
            return;
        }
        if t == "textarea" {
            let v = self.d.n(e).value.clone().unwrap_or_else(|| self.d.text_of(e));
            if !v.is_empty() {
                let mut c = self.item(DL_CLIP);
                (c.x, c.y, c.w, c.h) = (cx, cy, cw, ch);
                self.push(c);
                let mut yy = cy;
                for line in v.split('\n') {
                    if yy >= cy + ch {
                        break;
                    }
                    self.emit_text(cx, yy, f, line, col, e);
                    yy += line_h(&s, f);
                }
                let u = self.item(DL_UNCLIP);
                self.push(u);
            } else if let Some(p) = self.d.attr(e, "placeholder").map(String::from) {
                self.emit_text(cx, cy, f, &p, 0xFF8A8A90, e);
            }
            return;
        }
        if matches!(t, "iframe" | "video" | "embed" | "object") {
            let mut d = self.item(DL_RECT);
            (d.x, d.y, d.w, d.h) = (cx, cy, cw, ch);
            d.color = if t == "iframe" { 0xFFF4F4F6 } else { 0xFF202024 };
            self.push(d);
            let m = if t == "iframe" { "(quadro incorporado)" } else { "(mídia)" };
            let sf = font::get(FAM_SANS, FAM_SANS, 400, false, 13);
            self.emit_text(
                cx + (cw - font::width(sf, m)) / 2,
                cy + ch / 2 - 8,
                sf,
                m,
                if t == "iframe" { 0xFF8A8A90 } else { 0xFFB0B0B8 },
                e,
            );
        }
    }

    // --------------------------------------------------------- medidas
    fn measure(&mut self, e: NodeId) -> (i32, i32) {
        let nd = self.d.n(e);
        if nd.mgen == self.mgen && nd.mmin >= 0 {
            return (nd.mmin, nd.mmax);
        }
        if nd.mgen == self.mgen && nd.mmin == -2 {
            return (0, 0); // recursao
        }
        let sv = std::mem::replace(&mut self.on, false);
        let sfc = self.fc.take();
        self.intrinsic += 1;
        let mg = self.mgen;
        {
            let n = self.d.nm(e);
            n.mgen = mg;
            n.mmin = -2;
        }
        let a = self.layout_box(e, 0, 0, 0, -1, -1, 0).extent;
        let b = self.layout_box(e, 0, 0, BIG, -1, -1, 0).extent.max(a);
        {
            let n = self.d.nm(e);
            n.mmin = a;
            n.mmax = b;
        }
        self.intrinsic -= 1;
        self.fc = sfc;
        self.on = sv;
        (a, b)
    }
    /// largura de borda "encolher para caber" dentro de `avail`
    fn shrink_fit(&mut self, e: NodeId, avail: i32) -> i32 {
        let s = self.st(e);
        let (mn, mx) = self.measure(e);
        let ml = res(s.margin[3], avail);
        let mr = res(s.margin[1], avail);
        let w = mx.min(avail).max(mn) - ml - mr;
        w.max(0)
    }
    /// layout sem emitir (so a altura/largura)
    fn dry(&mut self, e: NodeId, x: i32, y: i32, cbw: i32, fw: i32, fh: i32) -> Out {
        let sv = std::mem::replace(&mut self.on, false);
        let o = self.layout_box(e, x, y, cbw, fw, fh, 0);
        self.on = sv;
        o
    }

    // --------------------------------------------------- posicionamento
    fn queue_abs(&mut self, n: NodeId, sx: i32, sy: i32) {
        if self.on {
            self.pend.push(Pend { n, sx, sy });
        }
    }
    fn layout_abs(&mut self, p: Pend) {
        let n = p.n;
        let s = self.st(n);
        let Cb { x: mut cx, y: mut cy, w: mut cw, h: mut ch } = self.cb;
        let fixed = s.position == POS_FIXED;
        if fixed {
            cx = 0;
            cy = 0;
            cw = self.vw;
            ch = self.vh;
            self.fixed_depth += 1;
        }
        let has_l = s.inset[3].kind == L_VAL;
        let has_r = s.inset[1].kind == L_VAL;
        let has_t = s.inset[0].kind == L_VAL;
        let has_b = s.inset[2].kind == L_VAL;
        let (l, r, t, b) = (res(s.inset[3], cw), res(s.inset[1], cw), res(s.inset[0], ch), res(s.inset[2], ch));
        let (ml, mr) = (res(s.margin[3], cw), res(s.margin[1], cw));
        let hpad = res(s.padding[1], cw) + res(s.padding[3], cw) + s.border_w[1] + s.border_w[3];
        let replaced = self.is_replaced(n);
        let mut bw = if s.width.kind == L_VAL {
            s.width.res(cw) + if s.box_border { 0 } else { hpad }
        } else if has_l && has_r {
            cw - l - r - ml - mr
        } else if replaced {
            self.replaced_size(n, cw).0 + hpad
        } else {
            self.shrink_fit(n, cw - if has_l { l } else { 0 } - if has_r { r } else { 0 })
        };
        if s.max_w.kind == L_VAL {
            let m = s.max_w.res(cw) + if s.box_border { 0 } else { hpad };
            bw = bw.min(m);
        }
        bw = bw.max(0);
        let mut x = if has_l {
            cx + l
        } else if has_r {
            cx + cw - r - bw - ml - mr
        } else {
            p.sx
        };
        if has_l && has_r && s.margin[3].kind == L_AUTO && s.margin[1].kind == L_AUTO {
            let rest = cw - l - r - bw;
            if rest > 0 {
                x += rest / 2 - ml;
            }
        }
        let vpad_a = res(s.padding[0], cw) + res(s.padding[2], cw) + s.border_w[0] + s.border_w[2];
        let mut fh = -1;
        if has_t && has_b && s.height.kind != L_VAL {
            fh = ch - t - b;
        } else if s.height.kind == L_VAL && s.height.pct != 0 && !replaced {
            fh = s.height.res(ch) + if s.box_border { 0 } else { vpad_a };
        } else if s.height.kind == L_VAL && !replaced {
            fh = s.height.px + if s.box_border { 0 } else { vpad_a };
        }
        let y = if has_t {
            cy + t
        } else if has_b {
            let o = self.dry(n, 0, 0, cw, bw, -1);
            cy + ch - b - o.h
        } else {
            p.sy
        };
        self.layout_box(n, x, y, cw, bw, fh, 0);
        if fixed {
            self.fixed_depth -= 1;
        }
    }
    /// move os itens [a, n) da display list para a posicao `at` (< a)
    fn dl_move_back(&mut self, a: usize, at: usize) {
        if !self.on || at >= a || a >= self.dl.it.len() {
            return;
        }
        let cnt = self.dl.it.len() - a;
        self.dl.it[at..].rotate_right(cnt);
    }
    /// posicionados do bloco: z-index negativo atras do conteudo, os demais
    /// na ordem crescente de z-index
    fn process_pending(&mut self, from: usize, behind: Option<usize>) {
        let mut list: Vec<Pend> = self.pend.split_off(from.min(self.pend.len()));
        list.sort_by_key(|p| self.d.n(p.n).cs.as_ref().map(|s| s.z_index).unwrap_or(0));
        let mut behind = behind;
        for p in list {
            let mark = self.mark();
            self.layout_abs(p);
            let z = self.st(p.n).z_index;
            if z < 0 {
                if let Some(b) = behind {
                    self.dl_move_back(mark, b);
                    behind = Some(b + self.mark() - mark);
                }
            }
        }
    }

    // ------------------------------------------------- linhas (inline)
    fn lb_begin(&self, s: &Rc<Style>, x0: i32, y: i32, w: i32) -> Lb {
        let f = sfont(s);
        let lh = line_h(s, f);
        let (a, d) = (font::ascent(f), font::descent(f));
        let hl = (lh - (a + d)) / 2;
        Lb {
            x0,
            y,
            w,
            x: s.indent,
            f: Vec::new(),
            maxw: 0,
            space: false,
            align: s.text_align,
            sasc: a + hl,
            sdesc: lh - (a + hl),
            lines: 0,
            indent: s.indent,
            bgnode: NONE,
            bs: s.clone(),
            l: x0,
            r: x0 + w,
            band_ok: false,
            defer: Vec::new(),
            carry: 0,
            carry_x: -1,
            clamp: s.line_clamp as i32,
            clamp_y: 0,
            vshift: 0,
        }
    }
    /// faixa livre para a linha que comeca agora
    fn lb_band(&self, lb: &mut Lb) {
        if lb.band_ok {
            return;
        }
        lb.band_ok = true;
        if self.fc_n() == 0 {
            return;
        }
        let (l, r) = self.fc_band(lb.y, lb.sasc + lb.sdesc, lb.l, lb.r);
        lb.x0 = l;
        lb.w = r - l;
    }
    /// nada coube ao lado dos floats: desce a linha ate o proximo fim de float
    fn lb_drop(&self, lb: &mut Lb) -> bool {
        if self.fc.is_none() || !lb.f.is_empty() || lb.w >= lb.r - lb.l {
            return false;
        }
        let ny = self.fc_below(lb.y, lb.sasc + lb.sdesc);
        if ny <= lb.y {
            return false;
        }
        lb.y = ny;
        lb.band_ok = false;
        lb.x0 = lb.l;
        lb.w = lb.r - lb.l;
        self.lb_band(lb);
        true
    }
    /// o elemento que originou o sublinhado
    fn deco_root(&self, mut n: NodeId) -> NodeId {
        loop {
            let p = self.d.n(n).parent;
            if p == NONE || self.d.n(p).typ != N_ELEM || !self.has_cs(p) || !self.has_cs(n) {
                return n;
            }
            let (ps, ns) = (self.st(p), self.st(n));
            if ps.underline == ns.underline && ps.strike == ns.strike && (ns.underline || ns.strike) {
                n = p;
            } else {
                return n;
            }
        }
    }
    fn lb_flush(&mut self, lb: &mut Lb, force: bool) {
        if lb.f.is_empty() && !force {
            return;
        }
        // -webkit-line-clamp: as linhas depois do corte ocupam lugar mas nao aparecem
        let clamped = lb.clamp > 0 && lb.lines >= lb.clamp;
        let on_sv = self.on;
        if clamped {
            self.on = false;
        }
        let (mut asc, mut desc) = (lb.sasc, lb.sdesc);
        for f in &lb.f {
            asc = asc.max(f.asc - f.shift);
            desc = desc.max(f.desc + f.shift);
        }
        let lw = lb.x;
        let free_w = lb.w - lw;
        let mut dx = 0;
        if free_w > 0 && lb.w < BIG / 2 {
            if lb.align == TA_CENTER {
                dx = free_w / 2;
            } else if lb.align == TA_RIGHT {
                dx = free_w;
            }
        }
        let base = lb.y + asc;
        if !lb.f.is_empty() {
            self.g_base = base;
        }
        let frags = std::mem::take(&mut lb.f);
        if self.on {
            // fundos de elementos inline
            let mut i = 0;
            while i < frags.len() {
                let f = &frags[i];
                if f.bg == NONE {
                    i += 1;
                    continue;
                }
                let mut j = i;
                while j + 1 < frags.len() && frags[j + 1].bg == f.bg {
                    j += 1;
                }
                let bs = self.st(f.bg);
                let pl = res(bs.padding[3], lb.w) + bs.border_w[3];
                let pr = res(bs.padding[1], lb.w) + bs.border_w[1];
                let pt = res(bs.padding[0], lb.w) + bs.border_w[0];
                let pb = res(bs.padding[2], lb.w) + bs.border_w[2];
                let bf = sfont(&bs);
                let top = base - font::ascent(bf) - pt;
                let h = font::ascent(bf) + font::descent(bf) + pt + pb;
                let x = lb.x0 + dx + f.x - pl;
                let w = frags[j].x + frags[j].w - f.x + pl + pr;
                if bs.bg >> 24 != 0 && !bs.masked {
                    let mut d = self.item(DL_RECT);
                    (d.x, d.y, d.w, d.h, d.color, d.radius, d.node) = (x, top, w, h, bs.bg, bs.radius as i16, f.bg);
                    self.push(d);
                }
                if bs.border_w.iter().any(|&b| b != 0) {
                    let mut d = self.item(DL_BORDER);
                    (d.x, d.y, d.w, d.h, d.radius) = (x, top, w, h, bs.radius as i16);
                    for k in 0..4 {
                        d.bw[k] = bs.border_w[k].clamp(0, 255) as u8;
                        d.bc[k] = bs.border_c[k];
                    }
                    self.push(d);
                }
                let fbg = f.bg;
                self.node_box(fbg, x, top, w, h);
                i = j + 1;
            }
            for i in 0..frags.len() {
                let f = &frags[i];
                let x = lb.x0 + dx + f.x;
                if !f.atomic {
                    let ty = base + f.shift - f.fasc;
                    if f.color >> 24 != 0 {
                        let mut d = self.item(DL_TEXT);
                        (d.x, d.y, d.w, d.h) = (x, ty, f.w, f.fasc + font::descent(f.font));
                        d.font = f.font;
                        d.s = f.s.clone();
                        d.color = f.color;
                        d.node = f.node;
                        d.ls = f.ls as i16;
                        self.push(d);
                        let px = font::px(f.font);
                        let th = if px >= 20 { 2 } else { 1 };
                        // a linha continua pelo espaco ate a proxima palavra decorada
                        let mut dw = f.w;
                        if let Some(nx) = frags.get(i + 1) {
                            if !nx.atomic
                                && nx.color == f.color
                                && nx.ul == f.ul
                                && nx.st == f.st
                                && nx.x > f.x + f.w
                                && self.deco_root(nx.node) == self.deco_root(f.node)
                            {
                                dw = nx.x - f.x;
                            }
                        }
                        if f.ul {
                            let mut u = self.item(DL_RECT);
                            (u.x, u.y, u.w, u.h, u.color) = (x, base + f.shift + (px + 9) / 10, dw, th, f.color);
                            self.push(u);
                        }
                        if f.st {
                            let mut u = self.item(DL_RECT);
                            (u.x, u.y, u.w, u.h, u.color) = (x, base + f.shift - font::ascent(f.font) * 3 / 10, dw, th, f.color);
                            self.push(u);
                        }
                    }
                    // caixa do texto para o nodo e seus ancestrais inline
                    let hh = f.fasc + font::descent(f.font);
                    let mut n = f.node;
                    let fw = f.w;
                    while n != NONE && self.has_cs(n) {
                        self.node_box(n, x, ty, fw, hh);
                        if self.st(n).display != D_INLINE {
                            break;
                        }
                        n = self.d.n(n).parent;
                    }
                } else {
                    let (node, y0, aw) = (f.node, base + f.shift - f.asc, f.aw);
                    self.layout_box(node, x, y0, lb.w, aw, -1, 0);
                }
            }
        }
        lb.maxw = lb.maxw.max(lw);
        lb.y += asc + desc;
        lb.x = 0;
        lb.carry_x = -1;
        lb.space = false;
        lb.lines += 1;
        self.on = on_sv;
        if lb.clamp > 0 && lb.lines == lb.clamp {
            lb.clamp_y = lb.y;
        }
        lb.x0 = lb.l;
        lb.w = lb.r - lb.l;
        lb.band_ok = false;
        let mut fr = frags;
        fr.clear();
        lb.f = fr;
        if !lb.defer.is_empty() {
            let nd = std::mem::take(&mut lb.defer);
            for n in nd {
                self.place_float(n, lb.l, lb.r, lb.y);
            }
        }
    }
    fn lb_end(&mut self, lb: &mut Lb) {
        self.lb_flush(lb, false);
        if !lb.defer.is_empty() {
            let nd = std::mem::take(&mut lb.defer);
            for n in nd {
                self.place_float(n, lb.l, lb.r, lb.y);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn text_frag(&self, lb: &mut Lb, st: &Style, f: FontId, s: &str, w: i32, node: NodeId, sp: i32) {
        let lh = line_h(st, f);
        let (a, d) = (font::ascent(f), font::descent(f));
        let hl = (lh - (a + d)) / 2;
        let mut color = if st.visibility { st.color } else { 0 };
        if st.opacity < 255 && color >> 24 != 0 {
            color = (color & 0xFFFFFF) | (((color >> 24) * st.opacity as u32 / 255) << 24);
        }
        let shift = lb.vshift;
        let x = lb.x + sp;
        lb.f.push(Frag {
            atomic: false,
            ul: st.underline,
            st: st.strike,
            x,
            w,
            asc: a + hl,
            desc: lh - (a + hl),
            fasc: a,
            shift,
            ls: st.letter_spacing,
            font: f,
            s: s.to_string(),
            color,
            node,
            bg: lb.bgnode,
            aw: 0,
        });
        lb.x = x + w;
        lb.space = false;
    }

    fn lb_word(&mut self, lb: &mut Lb, st: &Style, f: FontId, s: &str, node: NodeId, can_wrap: bool) {
        let s = transform(st, s);
        let ls = st.letter_spacing;
        // mede em 1/64 px e arredonda pela posicao acumulada na linha (como o
        // Chrome), nao palavra a palavra: o erro de varias palavras mudava a quebra
        let w64 = font::width64_ls(f, &s, ls);
        self.lb_band(lb);
        let sp64 = if lb.space && !lb.f.is_empty() { font::width64_ls(f, " ", ls) } else { 0 };
        let carry = if lb.carry_x == lb.x { lb.carry } else { 0 };
        let mut start64 = lb.x * 64 + carry + sp64;
        let mut sp = ((start64 + 32) >> 6) - lb.x;
        let mut w = ((start64 + w64 + 32) >> 6) - (lb.x + sp);
        if lb.x + sp + w > lb.w && !lb.f.is_empty() && can_wrap {
            self.lb_flush(lb, false);
            self.lb_band(lb);
            start64 = lb.x * 64;
            sp = 0;
            w = ((start64 + w64 + 32) >> 6) - lb.x;
        }
        while lb.f.is_empty() && lb.x + w > lb.w && self.lb_drop(lb) {}
        if st.break_words && can_wrap && w > lb.w - lb.x && lb.w > 0 && s.chars().count() > 1 {
            // quebra a palavra no meio (word-break / overflow-wrap)
            let cs: Vec<(usize, char)> = s.char_indices().collect();
            let mut i = 0;
            while i < cs.len() {
                let mut j = i;
                let mut ww = 0;
                while j < cs.len() {
                    let end = cs.get(j + 1).map(|c| c.0).unwrap_or(s.len());
                    let cw = font::width_ls(f, &s[cs[j].0..end], ls);
                    if lb.x + sp + ww + cw > lb.w && j > i {
                        break;
                    }
                    ww += cw;
                    j += 1;
                }
                let end = cs.get(j).map(|c| c.0).unwrap_or(s.len());
                self.text_frag(lb, st, f, &s[cs[i].0..end], ww, node, sp);
                sp = 0;
                i = j;
                if i < cs.len() {
                    self.lb_flush(lb, false);
                }
            }
            lb.carry_x = -1;
            return;
        }
        self.text_frag(lb, st, f, &s, w, node, sp);
        lb.carry = start64 + w64 - lb.x * 64;
        lb.carry_x = lb.x;
    }

    fn lb_text(&mut self, lb: &mut Lb, t: NodeId, st: &Rc<Style>, el: NodeId) {
        let f = sfont(st);
        let text = self.d.n(t).text.clone();
        let ws = st.white_space;
        self.lb_band(lb);
        if ws == WS_PRE || ws == WS_PRE_WRAP {
            let lines: Vec<&str> = text.split('\n').collect();
            let nl = lines.len();
            for (li, line) in lines.into_iter().enumerate() {
                // tabulacoes -> espacos
                let seg: String = if line.contains('\t') {
                    let mut o = String::new();
                    for c in line.chars() {
                        if c == '\t' {
                            let k = 8 - o.chars().count() % 8;
                            o.extend(std::iter::repeat_n(' ', k));
                        } else {
                            o.push(c);
                        }
                    }
                    o
                } else {
                    line.to_string()
                };
                if ws == WS_PRE {
                    if !seg.is_empty() {
                        lb.space = false;
                        let w = font::width_ls(f, &seg, st.letter_spacing);
                        self.text_frag(lb, st, f, &seg, w, el, 0);
                    }
                } else {
                    let b = seg.as_bytes();
                    let mut k = 0;
                    while k < b.len() {
                        let mut e = k;
                        while e < b.len() && b[e] != b' ' {
                            e += 1;
                        }
                        while e < b.len() && b[e] == b' ' {
                            e += 1;
                        }
                        let piece = &seg[k..e];
                        let w = font::width_ls(f, piece, st.letter_spacing);
                        if lb.x + w > lb.w && !lb.f.is_empty() {
                            self.lb_flush(lb, false);
                        }
                        self.text_frag(lb, st, f, piece, w, el, 0);
                        k = e;
                    }
                }
                if li + 1 < nl {
                    self.lb_flush(lb, true);
                }
            }
            return;
        }
        let can_wrap = ws != WS_NOWRAP;
        let b = text.as_bytes();
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            if crate::util::is_ws(c) {
                if c == b'\n' && ws == WS_PRE_LINE {
                    self.lb_flush(lb, true);
                } else if !lb.f.is_empty() || lb.x > lb.indent {
                    lb.space = true;
                }
                i += 1;
                continue;
            }
            let mut j = i;
            while j < b.len() && !crate::util::is_ws(b[j]) {
                j += 1;
            }
            self.lb_word(lb, st, f, &text[i..j], el, can_wrap);
            i = j;
        }
    }

    fn lb_atomic(&mut self, lb: &mut Lb, e: NodeId) {
        let s = self.st(e);
        self.lb_band(lb);
        // width em % sobre largura indefinida (medindo min/max-content) conta como auto
        let pct_indef = s.width.pct != 0 && (lb.w >= BIG / 2 || self.intrinsic > 0);
        let bw = if self.is_replaced(e) || (s.width.kind == L_VAL && !pct_indef) { -1 } else { self.shrink_fit(e, lb.w) };
        let o = self.dry(e, 0, 0, lb.w, bw, -1);
        let (ml, mr) = (res(s.margin[3], lb.w), res(s.margin[1], lb.w));
        let adv = o.w + ml + mr;
        let bsf = sfont(&lb.bs);
        let mut sp = if lb.space && !lb.f.is_empty() { font::width(bsf, " ") } else { 0 };
        if lb.x + sp + adv > lb.w && !lb.f.is_empty() {
            self.lb_flush(lb, false);
            sp = 0;
            self.lb_band(lb);
        }
        while lb.f.is_empty() && lb.x + adv > lb.w && self.lb_drop(lb) {}
        let h = o.h;
        let (asc, desc) = if s.valign == VA_MIDDLE {
            let a = h / 2 + font::px(bsf) / 4;
            (a, h - a)
        } else if s.valign == VA_TOP || s.valign == VA_BOTTOM || self.is_replaced(e) || o.base < 0 || s.overflow_hidden || h - o.base < 0 {
            (h, 0)
        } else {
            (o.base, h - o.base)
        };
        // layout_box recebe a borda da margem
        let x = lb.x + sp;
        lb.f.push(Frag {
            atomic: true,
            ul: false,
            st: false,
            x,
            w: o.w,
            asc,
            desc,
            fasc: 0,
            shift: lb.vshift,
            ls: 0,
            font: 0,
            s: String::new(),
            color: 0,
            node: e,
            bg: NONE,
            aw: o.w,
        });
        lb.x = x + adv;
        lb.space = false;
    }

    fn lb_node(&mut self, lb: &mut Lb, n: NodeId, parent_st: &Rc<Style>) {
        let typ = self.d.n(n).typ;
        if typ == N_TEXT {
            let el = self.d.n(n).parent;
            self.lb_text(lb, n, parent_st, el);
            return;
        }
        if typ != N_ELEM || !self.has_cs(n) {
            return;
        }
        let s = self.st(n);
        if s.hidden_clip {
            return;
        }
        if s.position == POS_ABSOLUTE || s.position == POS_FIXED {
            self.queue_abs(n, lb.x0 + lb.x, lb.y);
            return;
        }
        if self.d.is(n, "br") {
            self.lb_flush(lb, true);
            if s.clear != 0 && self.fc.is_some() {
                let c2 = self.fc_clear(s.clear, lb.y);
                if c2 > lb.y {
                    lb.y = c2;
                    lb.band_ok = false;
                }
            }
            return;
        }
        if s.floating != 0 && self.fc.is_some() {
            self.lb_band(lb);
            if lb.f.is_empty() {
                self.place_float(n, lb.l, lb.r, lb.y);
                lb.band_ok = false;
                lb.x0 = lb.l;
                lb.w = lb.r - lb.l;
            } else if lb.defer.len() < 16 {
                lb.defer.push(n);
            }
            return;
        }
        if self.is_replaced(n) || s.floating != 0 || matches!(s.display, D_INLINE_BLOCK | D_INLINE_FLEX | D_INLINE_GRID | D_INLINE_TABLE) {
            self.lb_atomic(lb, n);
            return;
        }
        if is_blocklevel(&s) {
            // bloco dentro de inline: termina a linha e ocupa a largura toda
            self.lb_flush(lb, false);
            let o = self.layout_box(n, lb.l, lb.y, lb.r - lb.l, -1, -1, 0);
            lb.y += o.h;
            lb.maxw = lb.maxw.max(o.extent);
            lb.x = 0;
            lb.space = false;
            lb.band_ok = false;
            return;
        }
        // inline comum
        self.lb_band(lb);
        let ml = res(s.margin[3], lb.w) + res(s.padding[3], lb.w) + s.border_w[3];
        let mr = res(s.margin[1], lb.w) + res(s.padding[1], lb.w) + s.border_w[1];
        if ml != 0 {
            if lb.space && !lb.f.is_empty() {
                lb.x += font::width(sfont(&s), " ");
                lb.space = false;
            }
            lb.x += ml;
        }
        let saved = lb.bgnode;
        if s.bg >> 24 != 0 || s.border_w.iter().any(|&b| b != 0) {
            lb.bgnode = n;
        }
        let hidden = s.opacity == 0;
        if hidden {
            self.hide_depth += 1;
        }
        let vs = lb.vshift;
        lb.vshift += va_shift(&s);
        for c in self.kids(n) {
            self.lb_node(lb, c, &s);
        }
        lb.vshift = vs;
        if hidden {
            self.hide_depth -= 1;
        }
        lb.bgnode = saved;
        lb.x += mr;
    }

    /// coloca um float: mede, acha o lugar entre l e r a partir de y, faz o layout
    fn place_float(&mut self, c: NodeId, l: i32, r: i32, y: i32) {
        let s = self.st(c);
        let cw = r - l;
        let bw = if !self.is_replaced(c) && s.width.kind != L_VAL { self.shrink_fit(c, cw) } else { -1 };
        let o = self.dry(c, 0, 0, cw, bw, -1);
        let (ml, mr) = (res(s.margin[3], cw), res(s.margin[1], cw));
        let mw = (o.w + ml + mr).max(0);
        let y = if s.clear != 0 { self.fc_clear(s.clear, y) } else { y };
        let (fx, fy) = self.fc_place(s.floating, mw, o.h, y, l, r);
        let o2 = self.layout_box(c, fx, fy, cw, o.w, -1, 0);
        self.fc_add(s.floating, fx, fy, fx + mw, fy + o2.h);
    }

    // ------------------------------------------------- fluxo de blocos
    /// Fluxo de blocos. `absorb`: as margens de cima dos primeiros filhos ja
    /// estao na margem do pai (colapsaram com ela). Devolve a altura do
    /// conteudo e a margem pendente no fim -- que o pai soma (`tail_out`
    /// falso) ou colapsa com a sua de baixo.
    #[allow(clippy::too_many_arguments)]
    fn layout_flow(&mut self, e: NodeId, cx: i32, cy: i32, cw: i32, extent: &mut i32, absorb: bool, tail_out: bool) -> (i32, (i32, i32)) {
        let s = self.st(e);
        // "tabela" sem linhas: a legenda nao alarga a caixa alem do min-content
        let table_like = s.display == D_TABLE || s.display == D_INLINE_TABLE;
        let mut lb: Option<Lb> = None;
        // y: fim do ultimo conteudo, sem a margem pendente
        let mut y = cy;
        let mut pend = (0, 0);
        let mut absorbing = absorb;
        for c in self.kids(e) {
            let typ = self.d.n(c).typ;
            if typ == N_TEXT {
                if lb.is_none() {
                    if all_ws(&self.d.n(c).text) && s.white_space != WS_PRE && s.white_space != WS_PRE_WRAP {
                        continue;
                    }
                    y += pend.0 + pend.1;
                    pend = (0, 0);
                    absorbing = false;
                    lb = Some(self.lb_begin(&s, cx, y, cw));
                }
                let l = lb.as_mut().unwrap();
                self.lb_text(l, c, &s, e);
                continue;
            }
            if typ != N_ELEM || !self.has_cs(c) {
                continue;
            }
            let cs = self.st(c);
            if cs.hidden_clip {
                continue;
            }
            let here = if absorbing { y } else { y + pend.0 + pend.1 };
            if cs.position == POS_ABSOLUTE || cs.position == POS_FIXED {
                let (sx, sy) = match &lb {
                    Some(l) => (cx + l.x, l.y),
                    None => (cx, here),
                };
                self.queue_abs(c, sx, sy);
                continue;
            }
            if cs.floating != 0 && self.fc.is_some() && lb.is_none() {
                self.place_float(c, cx, cx + cw, here);
                continue;
            }
            if is_blocklevel(&cs) && cs.floating == 0 {
                if let Some(mut l) = lb.take() {
                    self.lb_end(&mut l);
                    y = l.y;
                    *extent = (*extent).max(l.maxw);
                }
                let top = self.top_chain(c, cw, 0);
                let tsum = top.0 + top.1;
                // borda de cima do filho: margens colapsadas com as pendentes
                let mut ty = if absorbing && cs.clear == 0 {
                    y
                } else {
                    let m = mjoin(pend, top);
                    y + m.0 + m.1
                };
                let (mut bx, mut bcw) = (cx, cw);
                if self.fc_n() > 0 {
                    if cs.clear != 0 {
                        let c2 = self.fc_clear(cs.clear, ty);
                        if c2 > ty {
                            ty = c2;
                        }
                    }
                    if self.makes_bfc(c) {
                        // caixa com contexto proprio: fica ao lado dos floats
                        let need = if cs.width.kind == L_VAL && cs.width.pct == 0 { cs.width.px } else { 0 };
                        for _ in 0..64 {
                            let (l, r) = self.fc_band(ty, 1, cx, cx + cw);
                            bx = l;
                            bcw = r - l;
                            if (l == cx && r == cx + cw) || (bcw >= need && bcw > 0) {
                                break;
                            }
                            let ny = self.fc_below(ty, 1);
                            if ny <= ty {
                                break;
                            }
                            ty = ny;
                        }
                    }
                }
                let o = self.layout_box(c, bx, ty - tsum, bcw, -1, -1, 0);
                let bh = o.h - o.mt - o.mb;
                if bh <= 0 && cs.clear == 0 && self.empty_block(c, 0) {
                    // vazio: as margens atravessam e seguem pendentes
                    if !absorbing {
                        pend = mjoin(mjoin(pend, top), o.mbc);
                    }
                } else {
                    y = ty + bh;
                    pend = o.mbc;
                    absorbing = false;
                }
                let mut ext = o.extent;
                if table_like && cs.display == D_CAPTION {
                    ext = self.measure(c).0;
                }
                *extent = (*extent).max(ext);
                continue;
            }
            if lb.is_none() {
                y += pend.0 + pend.1;
                pend = (0, 0);
                absorbing = false;
                lb = Some(self.lb_begin(&s, cx, y, cw));
            }
            let l = lb.as_mut().unwrap();
            self.lb_node(l, c, &s);
        }
        if let Some(mut l) = lb {
            self.lb_end(&mut l);
            y = if l.clamp_y > 0 { l.clamp_y } else { l.y };
            *extent = (*extent).max(l.maxw);
        }
        if tail_out {
            (y - cy, pend)
        } else {
            (y - cy + pend.0 + pend.1, (0, 0))
        }
    }

    // ------------------------------------------------------------ flex
    fn text_item_layout(&mut self, t: NodeId, ps: &Rc<Style>, el: NodeId, x: i32, y: i32, w: i32) -> (i32, i32) {
        let mut lb = self.lb_begin(ps, x, y, w);
        lb.align = TA_LEFT;
        self.lb_text(&mut lb, t, ps, el);
        self.lb_end(&mut lb);
        (lb.y - y, lb.maxw)
    }
    fn item_measure(&mut self, it: &mut FItem, ps: &Rc<Style>, parent: NodeId) {
        if it.text {
            let sv = std::mem::replace(&mut self.on, false);
            it.mn = self.text_item_layout(it.n, ps, parent, 0, 0, 0).1;
            it.mx = self.text_item_layout(it.n, ps, parent, 0, 0, BIG).1;
            self.on = sv;
        } else {
            (it.mn, it.mx) = self.measure(it.n);
        }
    }
    /// itens de flex/grid; os absolutos saem daqui com a posicao estatica no
    /// inicio da caixa de conteudo (como se fossem o unico item)
    fn collect_items(&mut self, e: NodeId, cx: i32, cy: i32, cw: i32) -> Vec<FItem> {
        let mut v = Vec::new();
        for c in self.kids(e) {
            let nd = self.d.n(c);
            let text = nd.typ == N_TEXT && !all_ws(&nd.text);
            if !text && (nd.typ != N_ELEM || nd.cs.is_none() || self.st(c).hidden_clip) {
                continue;
            }
            if !text {
                let s = self.st(c);
                if s.position == POS_ABSOLUTE || s.position == POS_FIXED {
                    self.queue_abs(c, cx, cy);
                    continue;
                }
            }
            let mut f = FItem { n: c, text, shrink: 100, maxw: BIG, align: 255, ..Default::default() };
            if !text {
                let s = self.st(c);
                f.ml = res(s.margin[3], cw);
                f.mr = res(s.margin[1], cw);
                f.mt = res(s.margin[0], cw);
                f.mb = res(s.margin[2], cw);
                f.ml_auto = s.margin[3].kind == L_AUTO;
                f.mr_auto = s.margin[1].kind == L_AUTO;
                f.mt_auto = s.margin[0].kind == L_AUTO;
                f.mb_auto = s.margin[2].kind == L_AUTO;
                f.grow = s.flex_grow;
                f.shrink = s.flex_shrink;
                f.align = s.align_self;
                f.order = s.order;
            }
            v.push(f);
        }
        v.sort_by_key(|f| f.order); // estavel
        v
    }
    #[allow(clippy::too_many_arguments)]
    fn item_layout(&mut self, it: &FItem, ps: &Rc<Style>, parent: NodeId, x: i32, y: i32, cw: i32, w: i32, fh: i32) -> i32 {
        if it.text {
            return self.text_item_layout(it.n, ps, parent, x + it.ml, y, w).0;
        }
        let o = self.layout_box(it.n, x, y, cw, w, fh, 0);
        o.h - it.mt - it.mb
    }

    fn layout_flex(&mut self, e: NodeId, cx: i32, cy: i32, cw: i32, extent: &mut i32) -> i32 {
        let s = self.st(e);
        let mut it = self.collect_items(e, cx, cy, cw);
        let n = it.len();
        let gap_c = res(s.gap_col, cw);
        let gap_r = res(s.gap_row, cw);
        let mut y = cy;
        if s.flex_dir_col {
            for i in 0..n {
                let mut f = it[i].clone();
                let al = if f.align != 255 { f.align } else { s.align_items };
                let auto_w = f.text || self.st(f.n).width.kind != L_VAL;
                let w = if f.text {
                    self.item_measure(&mut f, &s, e);
                    f.mx.min(cw)
                } else if al == AI_STRETCH && auto_w {
                    cw - f.ml - f.mr
                } else if auto_w && !self.is_replaced(f.n) {
                    self.shrink_fit(f.n, cw)
                } else {
                    -1
                };
                let mut x = cx;
                let rest = cw - w - f.ml - f.mr;
                if w >= 0 && (f.ml_auto || f.mr_auto) {
                    // margens auto ganham do align-self
                    if rest > 0 && f.ml_auto {
                        x += if f.mr_auto { rest / 2 } else { rest };
                    }
                } else if w >= 0 && (al == AI_CENTER || al == AI_END) && rest > 0 {
                    x += if al == AI_CENTER { rest / 2 } else { rest };
                }
                if i > 0 {
                    y += gap_r;
                }
                let h = self.item_layout(&f, &s, e, x, y, cw, w, -1);
                y += h + f.mt + f.mb;
                let ext = if !f.text {
                    let (mn, mx) = self.measure(f.n);
                    if cw >= BIG / 2 {
                        mx
                    } else {
                        mn
                    }
                } else if cw >= BIG / 2 {
                    f.mx
                } else {
                    f.mn
                };
                *extent = (*extent).max(ext);
                it[i] = f;
            }
            return y - cy;
        }
        // direcao em linha
        for f in it.iter_mut() {
            self.item_measure(f, &s, e);
            if f.text {
                f.basis = f.mx;
                continue;
            }
            let is = self.st(f.n);
            let hpad = res(is.padding[1], cw) + res(is.padding[3], cw) + is.border_w[1] + is.border_w[3];
            let bb = if is.box_border { 0 } else { hpad };
            if is.flex_basis.kind == L_VAL && !(is.flex_basis.pct != 0 && cw >= BIG / 2) {
                f.basis = is.flex_basis.res(cw) + bb;
            } else if is.width.kind == L_VAL && !(is.width.pct != 0 && cw >= BIG / 2) {
                f.basis = is.width.res(cw) + bb;
            } else {
                f.basis = f.mx - f.ml - f.mr;
            }
            if cw >= BIG / 2 && f.grow > 0 {
                // medindo o max-content do container: quem cresce contribui com o
                // proprio max-content (flex:1 = base 0% nao zera a largura intrinseca)
                f.basis = f.basis.max(f.mx - f.ml - f.mr);
            }
            f.mn -= f.ml + f.mr;
            if is.min_w.kind == L_VAL {
                f.mn = is.min_w.res(cw) + bb;
            } else if is.overflow_hidden {
                f.mn = 0;
            } else if is.width.kind == L_VAL && !(is.width.pct != 0 && cw >= BIG / 2) {
                // min-width:auto = min(min-content do conteudo, width); measure() ja
                // inclui a width, entao o do conteudo vem depois, se precisar
                f.mn = f.mn.min(is.width.res(cw) + bb);
                f.cmin_pending = !self.is_replaced(f.n);
                if self.d.is(f.n, "svg") && self.d.attr(f.n, "width").is_none() {
                    f.mn = bb; // svg sem largura natural: o conteudo nao segura (Chrome encolhe ate 0)
                }
            }
            if is.max_w.kind == L_VAL {
                f.maxw = is.max_w.res(cw) + bb;
            }
            f.basis = f.basis.min(f.maxw);
            f.mn = f.mn.min(f.maxw);
            f.basis = f.basis.max(0);
        }
        let mut start = 0;
        while start < n {
            // monta uma linha pelo tamanho hipotetico (base presa entre min e max)
            let mut end = start;
            let mut used = 0;
            while end < n {
                let f = &it[end];
                let need = f.basis.min(f.maxw).max(f.mn) + f.ml + f.mr + if end > start { gap_c } else { 0 };
                if s.flex_wrap && end > start && used + need > cw {
                    break;
                }
                used += need;
                end += 1;
            }
            if used > cw && cw < BIG / 2 {
                for i in start..end {
                    if it[i].cmin_pending {
                        it[i].cmin_pending = false;
                        let n = it[i].n;
                        let is = self.st(n);
                        let hpad = res(is.padding[1], cw) + res(is.padding[3], cw) + is.border_w[1] + is.border_w[3];
                        let cm = self.dry(n, 0, 0, cw, hpad, -1).extent - it[i].ml - it[i].mr;
                        it[i].mn = it[i].mn.min(cm.max(hpad));
                    }
                }
            }
            resolve_flex(&mut it[start..end], cw, gap_c);
            let mut line_ext = 0;
            for i in start..end {
                line_ext += it[i].w + it[i].ml + it[i].mr + if i > start { gap_c } else { 0 };
            }
            *extent = (*extent).max(line_ext);
            let free_w = cw - line_ext;
            // margens auto absorvem o espaco livre
            let nauto: i32 = it[start..end].iter().map(|f| f.ml_auto as i32 + f.mr_auto as i32).sum();
            let mut x = cx;
            let mut between = 0;
            if free_w > 0 && cw < BIG / 2 {
                if nauto > 0 {
                    let each = free_w / nauto;
                    for f in &mut it[start..end] {
                        if f.ml_auto {
                            f.ml += each;
                        }
                        if f.mr_auto {
                            f.mr += each;
                        }
                    }
                } else {
                    let cnt = (end - start) as i32;
                    match s.justify {
                        JC_END => x += free_w,
                        JC_CENTER => x += free_w / 2,
                        JC_BETWEEN => {
                            if cnt > 1 {
                                between = free_w / (cnt - 1)
                            }
                        }
                        JC_AROUND => {
                            between = free_w / cnt;
                            x += between / 2;
                        }
                        JC_EVENLY => {
                            between = free_w / (cnt + 1);
                            x += between;
                        }
                        _ => {}
                    }
                }
            }
            // alturas (medindo)
            let mut line_h2 = 0;
            for i in start..end {
                let f = it[i].clone();
                let sv = std::mem::replace(&mut self.on, false);
                let h = self.item_layout(&f, &s, e, 0, 0, cw, f.w, -1);
                self.on = sv;
                it[i].h = h;
                line_h2 = line_h2.max(h + f.mt + f.mb);
            }
            if s.height.kind == L_VAL && s.height.pct == 0 && !s.flex_wrap {
                let hh = s.height.px
                    - if s.box_border { res(s.padding[0], cw) + res(s.padding[2], cw) + s.border_w[0] + s.border_w[2] } else { 0 };
                line_h2 = line_h2.max(hh);
            }
            for i in start..end {
                let f = it[i].clone();
                let al = if f.align != 255 { f.align } else { s.align_items };
                let mut yy = y;
                let mut fh = -1;
                let room = line_h2 - f.h - f.mt - f.mb;
                if f.mt_auto || f.mb_auto {
                    // margens auto ganham do align-self (e nao esticam)
                    if room > 0 && f.mt_auto {
                        yy += if f.mb_auto { room / 2 } else { room };
                    }
                } else if al == AI_CENTER {
                    yy += room / 2;
                } else if al == AI_END {
                    yy += room;
                } else if al == AI_STRETCH && !f.text && self.st(f.n).height.kind != L_VAL {
                    fh = line_h2 - f.mt - f.mb;
                }
                self.item_layout(&f, &s, e, x, yy, cw, f.w, fh);
                x += f.ml + f.w + f.mr + gap_c + between;
            }
            y += line_h2;
            if end < n {
                y += gap_r;
            }
            start = end;
        }
        y - cy
    }

    // ---------------------------------------------------------- tabela
    fn row_cells(&self, tr: NodeId) -> (Vec<NodeId>, Vec<usize>) {
        let (mut cells, mut spans) = (Vec::new(), Vec::new());
        let mut c = self.d.n(tr).first;
        while c != NONE && cells.len() < MAXCOLS {
            let nd = self.d.n(c);
            if nd.typ == N_ELEM && nd.cs.as_ref().is_some_and(|s| s.display != D_NONE) {
                let sp = nd.attr("colspan").map(|v| crate::util::atoi(v).clamp(1, MAXCOLS as i32) as usize).unwrap_or(1);
                cells.push(c);
                spans.push(sp);
            }
            c = nd.next;
        }
        (cells, spans)
    }

    fn layout_table(&mut self, t: NodeId, cx: i32, cy: i32, cw: i32, extent: &mut i32) -> i32 {
        struct TRow {
            tr: NodeId,
            cell: Vec<NodeId>,
            span: Vec<usize>,
        }
        let s = self.st(t);
        let mut rows: Vec<TRow> = Vec::new();
        let mut y = cy;
        let mut c = self.d.n(t).first;
        while c != NONE {
            let nd = self.d.n(c);
            let next = nd.next;
            if nd.typ != N_ELEM || nd.cs.is_none() {
                c = next;
                continue;
            }
            let cs = self.st(c);
            match cs.display {
                D_ROW => {
                    let (cell, span) = self.row_cells(c);
                    rows.push(TRow { tr: c, cell, span });
                }
                D_ROW_GROUP => {
                    let mut r = self.d.n(c).first;
                    while r != NONE {
                        if self.d.n(r).typ == N_ELEM && self.d.n(r).cs.as_ref().is_some_and(|s| s.display == D_ROW) {
                            let (cell, span) = self.row_cells(r);
                            rows.push(TRow { tr: r, cell, span });
                        }
                        r = self.d.n(r).next;
                    }
                }
                D_CELL => {
                    // celulas soltas: uma linha anonima
                    let mut row = TRow { tr: NONE, cell: Vec::new(), span: Vec::new() };
                    let mut k = c;
                    let mut last = c;
                    while k != NONE && row.cell.len() < MAXCOLS {
                        let kn = self.d.n(k);
                        if kn.typ == N_ELEM && kn.cs.is_some() {
                            if self.st(k).display != D_CELL {
                                break;
                            }
                            row.cell.push(k);
                            row.span.push(1);
                            last = k;
                        }
                        k = kn.next;
                    }
                    rows.push(row);
                    c = self.d.n(last).next;
                    continue;
                }
                _ => {
                    if cs.display == D_CAPTION || is_blocklevel(&cs) {
                        let o = self.layout_box(c, cx, y, cw, -1, -1, 0);
                        y += o.h;
                    }
                }
            }
            c = next;
        }
        let ncol = rows.iter().map(|r| r.span.iter().sum::<usize>()).max().unwrap_or(0).min(MAXCOLS);
        let sp = res(s.gap_col, cw);
        let mut mn = vec![0i32; ncol];
        let mut mx = vec![0i32; ncol];
        let mut pct = vec![0i32; ncol];
        for pass in 0..2 {
            // 1o celulas simples, depois as com colspan
            for r in &rows {
                let mut col = 0;
                for i in 0..r.cell.len() {
                    if col >= ncol {
                        break;
                    }
                    let c = r.cell[i];
                    let span = r.span[i].min(ncol - col);
                    if (span == 1) == (pass == 0) {
                        let (a, b) = self.measure(c);
                        let cs = self.st(c);
                        if cs.width.kind == L_VAL && cs.width.pct != 0 && span == 1 && cs.width.pct > pct[col] {
                            pct[col] = cs.width.pct;
                        }
                        if span == 1 {
                            mn[col] = mn[col].max(a);
                            mx[col] = mx[col].max(b);
                        } else {
                            let mut cm: i32 = mn[col..col + span].iter().sum();
                            let mut cx2: i32 = mx[col..col + span].iter().sum();
                            cm += sp * (span as i32 - 1);
                            cx2 += sp * (span as i32 - 1);
                            if a > cm {
                                for k in 0..span {
                                    mn[col + k] += (a - cm) / span as i32;
                                }
                            }
                            if b > cx2 {
                                for k in 0..span {
                                    mx[col + k] += (b - cx2) / span as i32;
                                }
                            }
                        }
                    }
                    col += span;
                }
            }
        }
        for k in 0..ncol {
            mx[k] = mx[k].max(mn[k]);
        }
        let avail = (cw - sp * (ncol as i32 + 1)).max(0);
        let mut w = vec![0i32; ncol];
        let (mut smin, mut smax) = (0i32, 0i32);
        let mut rest = avail;
        for k in 0..ncol {
            if pct[k] != 0 && cw < BIG / 2 {
                w[k] = ((avail as i64 * pct[k] as i64 / 10000) as i32).max(mn[k]);
                rest -= w[k];
            } else {
                smin += mn[k];
                smax += mx[k];
            }
        }
        rest = rest.max(0);
        for k in 0..ncol {
            if pct[k] != 0 && cw < BIG / 2 {
                continue;
            }
            if smax <= rest {
                w[k] = mx[k];
                if smax > 0 && cw < BIG / 2 {
                    w[k] += ((rest - smax) as i64 * mx[k] as i64 / smax as i64) as i32;
                }
            } else if smin >= rest {
                w[k] = mn[k];
            } else {
                w[k] = mn[k] + ((rest - smin) as i64 * (mx[k] - mn[k]) as i64 / (smax - smin).max(1) as i64) as i32;
            }
        }
        if smax == 0 && rest > 0 && cw < BIG / 2 {
            let free_cols = pct.iter().filter(|&&p| p == 0).count() as i32;
            for k in 0..ncol {
                if pct[k] == 0 && free_cols > 0 {
                    w[k] = rest / free_cols;
                }
            }
        }
        let total = sp + w.iter().map(|x| x + sp).sum::<i32>();
        *extent = (*extent).max(total);
        if !rows.is_empty() {
            y += sp;
        }
        for row in &rows {
            let mut rh = 0;
            let mut hs = vec![0i32; row.cell.len()];
            if row.tr != NONE {
                let ts = self.st(row.tr);
                if ts.height.kind == L_VAL && ts.height.pct == 0 {
                    rh = ts.height.px;
                }
            }
            let mut col = 0;
            for i in 0..row.cell.len() {
                if col >= ncol {
                    break;
                }
                let span = row.span[i].min(ncol - col);
                let cwid: i32 = (0..span).map(|k| w[col + k] + if k > 0 { sp } else { 0 }).sum();
                let o = self.dry(row.cell[i], 0, 0, cwid, cwid, -1);
                hs[i] = o.h;
                rh = rh.max(o.h);
                col += span;
            }
            if row.tr != NONE && self.on {
                let rs = self.st(row.tr);
                if rs.bg >> 24 != 0 && rs.visibility {
                    let mut d = self.item(DL_RECT);
                    (d.x, d.y, d.w, d.h, d.color) = (cx + sp, y, total - 2 * sp, rh, rs.bg);
                    self.push(d);
                }
                self.node_box(row.tr, cx + sp, y, total - 2 * sp, rh);
            }
            let mut x = cx + sp;
            col = 0;
            for i in 0..row.cell.len() {
                if col >= ncol {
                    break;
                }
                let span = row.span[i].min(ncol - col);
                let cwid: i32 = (0..span).map(|k| w[col + k] + if k > 0 { sp } else { 0 }).sum();
                let c = row.cell[i];
                let mut va = self.st(c).valign;
                if va == VA_BASELINE && row.tr != NONE && self.st(row.tr).valign != VA_BASELINE {
                    va = self.st(row.tr).valign;
                }
                let shift = match va {
                    VA_BOTTOM => rh - hs[i],
                    VA_MIDDLE => (rh - hs[i]) / 2,
                    _ => 0,
                };
                self.layout_box(c, x, y, cwid, cwid, rh, shift);
                x += cwid + sp;
                col += span;
            }
            y += rh + sp;
        }
        y - cy
    }

    fn table_has_rows(&self, t: NodeId) -> bool {
        self.d.children(t).any(|c| {
            let nd = self.d.n(c);
            nd.typ == N_ELEM && nd.cs.as_ref().is_some_and(|s| matches!(s.display, D_ROW | D_ROW_GROUP | D_CELL))
        })
    }

    // ----------------------------------------------------------- caixa
    fn list_marker(&mut self, e: NodeId, cx: i32, cy: i32) {
        let s = self.st(e);
        if !self.on || s.list_style == LS_NONE || !s.visibility {
            return;
        }
        let f = sfont(&s);
        let txt = if matches!(s.list_style, LS_DECIMAL | LS_ALPHA | LS_ROMAN) {
            let par = self.d.n(e).parent;
            let mut idx = self.d.attr(par, "start").map(crate::util::atoi).unwrap_or(1);
            let mut p = self.d.n(e).prev;
            while p != NONE {
                let pn = self.d.n(p);
                if pn.typ == N_ELEM && pn.cs.as_ref().is_some_and(|s| s.display == D_LIST_ITEM) {
                    idx += 1;
                }
                p = pn.prev;
            }
            if let Some(v) = self.d.attr(e, "value") {
                idx = crate::util::atoi(v);
            }
            match s.list_style {
                LS_ALPHA => format!("{}.", (b'a' + ((idx - 1).rem_euclid(26)) as u8) as char),
                LS_ROMAN => {
                    const R: [&str; 12] = ["i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x", "xi", "xii"];
                    format!("{}.", if (1..=12).contains(&idx) { R[idx as usize - 1] } else { "?" })
                }
                _ => format!("{idx}."),
            }
        } else {
            match s.list_style {
                LS_CIRCLE => "\u{25E6}",
                LS_SQUARE => "\u{25AA}",
                _ => "\u{2022}",
            }
            .to_string()
        };
        let lh = line_h(&s, f);
        let (a, d) = (font::ascent(f), font::descent(f));
        let top = cy + (lh - (a + d)) / 2;
        let w = font::width(f, &txt);
        self.emit_text(cx - w - font::px(f) / 2, top, f, &txt, s.color, e);
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_box(&mut self, e: NodeId, x: i32, y: i32, cbw: i32, forced_w: i32, forced_h: i32, cshift: i32) -> Out {
        let s = self.st(e);
        let mt = res(s.margin[0], cbw);
        let mut mr = res(s.margin[1], cbw);
        let mb = res(s.margin[2], cbw);
        let mut ml = res(s.margin[3], cbw);
        let pt = res(s.padding[0], cbw).max(0);
        let pr = res(s.padding[1], cbw).max(0);
        let pb = res(s.padding[2], cbw).max(0);
        let pl = res(s.padding[3], cbw).max(0);
        let [bt, br, bb, bl] = s.border_w;
        let ml_auto = s.margin[3].kind == L_AUTO;
        let mr_auto = s.margin[1].kind == L_AUTO;
        let hpad = pl + pr + bl + br;
        let vpad = pt + pb + bt + bb;
        let replaced = self.is_replaced(e);
        let mut px_width = false;
        let (rw, rh) = if replaced { self.replaced_size(e, cbw) } else { (0, 0) };
        let is_table = s.display == D_TABLE || s.display == D_INLINE_TABLE;
        let measuring_self = {
            let nd = self.d.n(e);
            nd.mgen == self.mgen && nd.mmin == -2
        };
        let mut bw = if forced_w >= 0 {
            forced_w
        } else if replaced {
            rw + hpad
        } else if s.width.kind == L_VAL && !(s.width.pct != 0 && cbw >= BIG / 2) {
            px_width = s.width.pct == 0;
            s.width.res(cbw) + if s.box_border { 0 } else { hpad }
        } else if is_table && !measuring_self {
            self.shrink_fit(e, cbw)
        } else if s.width.kind >= L_MAXC && !measuring_self {
            match s.width.kind {
                L_MAXC => (self.measure(e).1 - ml - mr).max(0),
                L_MINC => (self.measure(e).0 - ml - mr).max(0),
                _ => self.shrink_fit(e, cbw),
            }
        } else {
            cbw - ml - mr
        };
        if forced_w < 0 && !replaced {
            let bb2 = if s.box_border { 0 } else { hpad };
            if s.max_w.kind == L_VAL && !(s.max_w.pct != 0 && cbw >= BIG / 2) {
                bw = bw.min(s.max_w.res(cbw) + bb2);
            }
            if s.min_w.kind == L_VAL && !(s.min_w.pct != 0 && cbw >= BIG / 2) {
                bw = bw.max(s.min_w.res(cbw) + bb2);
            }
        }
        bw = bw.max(hpad);
        let oml = if ml_auto { 0 } else { ml };
        let omr = if mr_auto { 0 } else { mr };
        if forced_w < 0 && cbw < BIG / 2 {
            let rest = cbw - bw - ml - mr;
            // pai com -webkit-center: bloco sem margem auto tambem centraliza
            let wk =
                !ml_auto && !mr_auto && s.floating == 0 && s.position != POS_ABSOLUTE && s.position != POS_FIXED && is_blocklevel(&s) && {
                    let p = self.d.n(e).parent;
                    p != NONE && self.has_cs(p) && self.st(p).wk_center
                };
            if rest > 0 && wk {
                ml += rest / 2;
            } else if rest > 0 {
                if ml_auto && mr_auto {
                    ml += rest / 2;
                    mr += rest - rest / 2;
                } else if ml_auto {
                    ml += rest;
                } else if mr_auto {
                    mr += rest;
                }
            }
        }
        let _ = mr;
        // margem de cima ja colapsada com a dos primeiros filhos
        let ctop = !replaced && self.collapses_top(e);
        let cbot = !replaced && self.collapses_bottom(e);
        let mt = if ctop {
            let c = mjoin(msplit(mt), self.first_chain(e, bw - hpad, 0));
            c.0 + c.1
        } else {
            mt
        };
        let mut tail = (0, 0);
        let bx = x + ml;
        let by = y + mt;
        let start = self.mark();
        let hidden = s.opacity == 0;
        if hidden {
            self.hide_depth += 1;
        }
        let (mut hit_i, mut bg_i, mut bd_i, mut clip_i): (Option<usize>, Option<usize>, Option<usize>, Option<usize>) =
            (None, None, None, None);
        {
            let mut d = self.item(DL_HIT);
            d.node = e;
            hit_i = self.push(d).or(hit_i);
        }
        let canvas = self.on && self.dl.bg_node == e;
        if s.bg >> 24 != 0 && s.visibility && !canvas && !s.masked {
            let mut d = self.item(DL_RECT);
            (d.color, d.radius, d.node) = (s.bg, s.radius as i16, e);
            bg_i = self.push(d);
        }
        // imagens de fundo e de mascara: baixadas como as <img> (URL absoluta)
        let (mut bg_img, mut mask_img) = (None, None);
        if s.visibility && self.on {
            if let Some(u) = &s.bg_url {
                bg_img = crate::paint::image::get(u);
            }
            if s.masked {
                if let Some(u) = &s.mask_url {
                    mask_img = crate::paint::image::get(u);
                }
            }
        }
        if (bt | br | bb | bl) != 0 && s.visibility {
            let mut d = self.item(DL_BORDER);
            d.radius = s.radius as i16;
            for k in 0..4 {
                d.bw[k] = s.border_w[k].clamp(0, 255) as u8;
                d.bc[k] = s.border_c[k];
            }
            bd_i = self.push(d);
        }
        if s.overflow_hidden {
            let d = self.item(DL_CLIP);
            clip_i = self.push(d);
        }
        let cx = bx + bl + pl;
        let cy = by + bt + pt;
        let cw = bw - hpad;
        // bloco que contem os absolutos
        let saved_cb = self.cb;
        let pmark = self.pend.len();
        if s.position != POS_STATIC {
            self.cb = Cb { x: bx + bl, y: by + bt, w: bw - bl - br, h: 0 };
        }
        let content = self.mark();
        let mut extent = 0;
        let saved_base = self.g_base;
        self.g_base = NOBASE;
        // contexto de floats proprio
        let mut has_fc = false;
        let mut saved_fc = None;
        if self.intrinsic == 0 && !replaced && (self.fc.is_none() || self.makes_bfc(e)) {
            saved_fc = self.fc.replace(FCtx::default());
            has_fc = true;
        }
        {
            let mut dh = -1;
            if forced_h >= 0 {
                dh = forced_h - vpad;
            } else if s.height.kind == L_VAL && s.height.pct == 0 {
                dh = s.height.px - if s.box_border { vpad } else { 0 };
            } else if s.height.kind == L_VAL {
                let p = self.d.n(e).parent;
                let ph = if self.d.is(e, "html") || p == NONE { self.vh } else { self.definite_h(p, 0) };
                if ph >= 0 {
                    dh = s.height.res(ph) - if s.box_border { vpad } else { 0 };
                }
            } else if !replaced && s.aspect != 0 && cw > 0 && cw < BIG / 2 {
                dh = (cw as i64 * 1000 / s.aspect as i64) as i32;
            }
            if dh < 0 && dh != -1 {
                dh = 0;
            }
            let lg = self.lgen;
            let n = self.d.nm(e);
            n.defh = dh;
            n.defh_gen = lg;
        }
        let mut ch;
        if replaced {
            ch = rh;
            self.emit_replaced(e, cx, cy, cw, ch);
            extent = rw;
        } else {
            ch = match s.display {
                D_FLEX | D_INLINE_FLEX => self.layout_flex(e, cx, cy, cw, &mut extent),
                D_GRID | D_INLINE_GRID => self.layout_grid(e, cx, cy, cw, &mut extent),
                D_TABLE | D_INLINE_TABLE if self.table_has_rows(e) => self.layout_table(e, cx, cy, cw, &mut extent),
                _ => {
                    let (h, t) = self.layout_flow(e, cx, cy, cw, &mut extent, ctop, cbot);
                    tail = t;
                    h
                }
            };
        }
        if has_fc {
            // o contexto contem os seus floats
            let own = std::mem::replace(&mut self.fc, saved_fc);
            if let Some(own) = own {
                if !own.f.is_empty() {
                    let fb = own.f.iter().map(|f| f.y1).max().unwrap_or(0) - cy;
                    ch = ch.max(fb);
                }
            }
        }
        if s.display == D_LIST_ITEM {
            self.list_marker(e, cx, cy);
        }
        if !replaced && s.height.kind == L_VAL && s.height.pct == 0 {
            ch = s.height.px - if s.box_border { vpad } else { 0 };
        } else if !replaced && s.height.kind == L_VAL && s.height.pct != 0 && self.definite_h(e, 0) >= 0 {
            ch = self.definite_h(e, 0);
        } else if !replaced && s.aspect != 0 && cw > 0 && cw < BIG / 2 {
            let ah =
                ((if s.box_border { cw + hpad } else { cw }) as i64 * 1000 / s.aspect as i64) as i32 - if s.box_border { vpad } else { 0 };
            ch = ch.max(ah);
        }
        if s.min_h.kind == L_VAL && s.min_h.pct == 0 {
            ch = ch.max(s.min_h.px - if s.box_border { vpad } else { 0 });
        } else if s.min_h.kind == L_VAL && s.min_h.pct >= 10000 && s.display != D_INLINE {
            let p = self.d.n(e).parent;
            if p != NONE && self.d.is(p, "html") {
                ch = ch.max(self.vh - vpad);
            }
        }
        if s.max_h.kind == L_VAL && s.max_h.pct == 0 {
            ch = ch.min(s.max_h.px - if s.box_border { vpad } else { 0 });
        }
        ch = ch.max(0);
        let mut bh = ch + vpad;
        if forced_h > bh {
            bh = forced_h;
        }
        if cshift != 0 {
            self.dl_shift(content, 0, cshift);
        }
        if self.on {
            let set = |it: &mut Vec<DItem>, i: Option<usize>, r: (i32, i32, i32, i32)| {
                if let Some(i) = i {
                    (it[i].x, it[i].y, it[i].w, it[i].h) = r;
                }
            };
            set(&mut self.dl.it, hit_i, (bx, by, bw, bh));
            set(&mut self.dl.it, bg_i, (bx, by, bw, bh));
            set(&mut self.dl.it, bd_i, (bx, by, bw, bh));
            set(&mut self.dl.it, clip_i, (bx + bl, by + bt, bw - bl - br, bh - bt - bb));
            let insert_at = |bg_i: Option<usize>, hit_i: Option<usize>| bg_i.map(|b| b + 1).or(hit_i.map(|h| h + 1)).unwrap_or(start);
            // gradiente de fundo: logo depois da cor
            if let Some(gs) = &s.bg_grad {
                if s.visibility && self.hide_depth == 0 && bw > 0 && bh > 0 && !s.masked {
                    if let Some(g) = crate::paint::gradient::build(gs, bw, bh) {
                        let mut tmp = self.item(DL_GRAD);
                        (tmp.x, tmp.y, tmp.w, tmp.h, tmp.radius, tmp.alpha, tmp.node) =
                            (bx, by, bw, bh, s.radius as i16, s.opacity as u8, e);
                        tmp.grad = Some(Rc::new(g));
                        let at = insert_at(bg_i, hit_i);
                        self.dl.it.insert(at, tmp);
                        clip_i = clip_i.map(|c| if c >= at { c + 1 } else { c });
                        bd_i = bd_i.map(|c| if c >= at { c + 1 } else { c });
                        bg_i = Some(at);
                    }
                }
            }
            // fundo (imagem) e icone por mascara: antes do conteudo
            for layer in 0..2 {
                let mk = layer == 1;
                let im = if mk {
                    if s.masked && s.bg >> 24 != 0 {
                        mask_img.clone()
                    } else {
                        None
                    }
                } else if s.masked && s.mask_url.is_some() {
                    None
                } else {
                    bg_img.clone()
                };
                let Some(im) = im.filter(|i| i.ready()) else { continue };
                if !s.visibility {
                    continue;
                }
                let (px0, py0, pw, ph) = (bx + bl, by + bt, bw - bl - br, bh - bt - bb);
                if pw <= 0 || ph <= 0 || self.hide_depth > 0 {
                    continue;
                }
                let mut tmp = self.item(if mk { DL_MASK } else { DL_BGIMAGE });
                (tmp.x, tmp.y, tmp.w, tmp.h, tmp.alpha, tmp.color, tmp.node) = (px0, py0, pw, ph, s.opacity as u8, s.bg, e);
                let (szk, sw, sh, ppx, ppy) = if mk {
                    (s.mask_szk, s.mask_sw, s.mask_sh, s.mask_px, s.mask_py)
                } else {
                    (s.bg_szk, s.bg_sw, s.bg_sh, s.bg_px, s.bg_py)
                };
                (tmp.ix, tmp.iy, tmp.iw, tmp.ih) = layer_tile(im.size(), szk, sw, sh, ppx, ppy, pw, ph);
                tmp.rep = if mk { s.mask_rep } else { s.bg_rep };
                tmp.img = Some(im);
                let at = insert_at(bg_i, hit_i);
                self.dl.it.insert(at, tmp);
                clip_i = clip_i.map(|c| if c >= at { c + 1 } else { c });
                bd_i = bd_i.map(|c| if c >= at { c + 1 } else { c });
                bg_i = Some(at);
            }
            if clip_i.is_some() {
                let u = self.item(DL_UNCLIP);
                self.push(u);
            }
            let lg = self.lgen;
            let n = self.d.nm(e);
            n.lgen = lg;
            (n.bx, n.by, n.bw, n.bh) = (bx, by, bw, bh);
        }
        let _ = bd_i;
        if s.position != POS_STATIC {
            self.cb.h = bh - bt - bb;
            self.process_pending(pmark, if self.on { Some(content) } else { None });
            self.cb = saved_cb;
        }
        if self.on && (s.tx.px != 0 || s.tx.pct != 0 || s.ty.px != 0 || s.ty.pct != 0) {
            self.dl_shift(start, s.tx.res(bw), s.ty.res(bh));
        }
        if s.position == POS_RELATIVE || s.position == POS_STICKY {
            let dx = if s.inset[3].kind == L_VAL {
                res(s.inset[3], cbw)
            } else if s.inset[1].kind == L_VAL {
                -res(s.inset[1], cbw)
            } else {
                0
            };
            let dy = if s.position == POS_STICKY {
                0
            } else if s.inset[0].kind == L_VAL {
                res(s.inset[0], cbw)
            } else if s.inset[2].kind == L_VAL {
                -res(s.inset[2], cbw)
            } else {
                0
            };
            self.dl_shift(start, dx, dy);
        }
        if hidden {
            self.hide_depth -= 1;
        }
        let base = if self.g_base == NOBASE { -1 } else { self.g_base - y };
        if self.g_base == NOBASE || s.floating != 0 || s.position == POS_ABSOLUTE || s.position == POS_FIXED {
            self.g_base = saved_base;
        }
        let mut extent_out = (if px_width { bw } else { extent + hpad }) + oml + omr;
        if replaced {
            extent_out = bw + oml + omr;
        }
        // a de baixo colapsa com a pendente do ultimo filho
        let mbc = if cbot { mjoin(msplit(mb), tail) } else { msplit(mb) };
        let mb = mbc.0 + mbc.1;
        Out { w: bw, h: mt + bh + mb, extent: extent_out, base, mt, mb, mbc }
    }
}

const MAXCOLS: usize = 64;

/// ladrilho de uma camada de fundo/mascara numa caixa pw x ph
#[allow(clippy::too_many_arguments)]
fn layer_tile(isz: (i32, i32), szk: u8, sw: Len, sh: Len, px: Len, py: Len, pw: i32, ph: i32) -> (i32, i32, i32, i32) {
    let iw = if isz.0 > 0 { isz.0 } else { pw };
    let ih = if isz.1 > 0 { isz.1 } else { ph };
    let (mut w, mut h) = (iw, ih);
    if szk == 1 || szk == 2 {
        // cover: a maior escala; contain: a menor
        let wide = pw as i64 * ih as i64 > ph as i64 * iw as i64;
        if (szk == 1) == wide {
            w = pw;
            h = (ih as i64 * pw as i64 / iw as i64) as i32;
        } else {
            h = ph;
            w = (iw as i64 * ph as i64 / ih as i64) as i32;
        }
    } else if szk == 3 {
        let (hw, hh) = (sw.kind == L_VAL, sh.kind == L_VAL);
        if hw {
            w = sw.res(pw);
        }
        if hh {
            h = sh.res(ph);
        }
        if hw && !hh && iw != 0 {
            h = (ih as i64 * w as i64 / iw as i64) as i32;
        }
        if hh && !hw && ih != 0 {
            w = (iw as i64 * h as i64 / ih as i64) as i32;
        }
    }
    let (w, h) = (w.max(1), h.max(1));
    let ox = px.px + (px.pct as i64 * (pw - w) as i64 / 10000) as i32;
    let oy = py.px + (py.pct as i64 * (ph - h) as i64 / 10000) as i32;
    (ox, oy, w, h)
}

/// Layout do documento inteiro (ja estilizado) na display list.
pub fn layout_doc(d: &mut Doc, dl: &mut DList, vw: i32, vh: i32) {
    dl.clear();
    let mgen = MGEN.fetch_add(1, Ordering::Relaxed) + 1;
    let lgen = LGEN.fetch_add(1, Ordering::Relaxed) + 1;
    let html = d.children(d.root).find(|&c| d.n(c).typ == N_ELEM).unwrap_or(NONE);
    dl.bg = 0xFFFFFFFF;
    dl.bg_node = NONE;
    if html == NONE || d.n(html).cs.is_none() {
        dl.width = vw;
        dl.height = 0;
        return;
    }
    // fundo do canvas: do <html>, ou propagado do <body>
    let body = d.body();
    let hbg = d.n(html).cs.as_ref().map(|s| s.bg).unwrap_or(0);
    let bbg = if body != NONE { d.n(body).cs.as_ref().map(|s| s.bg).unwrap_or(0) } else { 0 };
    if hbg >> 24 != 0 {
        dl.bg = hbg;
        dl.bg_node = html;
    } else if bbg >> 24 != 0 {
        dl.bg = bbg;
        dl.bg_node = body;
    }
    if dl.bg >> 24 < 255 {
        dl.bg = mix(0xFFFFFF, dl.bg & 0xFFFFFF, dl.bg >> 24) | 0xFF000000;
    }
    let mut l = Layout {
        d,
        dl: std::mem::take(dl),
        on: true,
        mgen,
        lgen,
        vw,
        vh,
        fixed_depth: 0,
        hide_depth: 0,
        g_base: NOBASE,
        fc: None,
        intrinsic: 0,
        pend: Vec::new(),
        cb: Cb { x: 0, y: 0, w: vw, h: vh },
    };
    let o = l.layout_box(html, 0, 0, vw, -1, vh, 0);
    l.cb = Cb { x: 0, y: 0, w: vw, h: o.h.max(vh) };
    l.process_pending(0, Some(0));
    let mut maxy = o.h;
    for it in &l.dl.it {
        if it.fixed || it.kind == DL_HIT || it.kind == DL_CLIP {
            continue;
        }
        maxy = maxy.max(it.y + it.h);
    }
    *dl = std::mem::take(&mut l.dl);
    dl.width = vw;
    dl.height = maxy;
}

/// Elemento no ponto (coordenadas da vista).
pub fn layout_hit(d: &Doc, dl: &DList, x: i32, y: i32, scroll: i32) -> NodeId {
    // os fixos sao pintados por cima: testados primeiro
    for pass in [true, false] {
        for it in dl.it.iter().rev() {
            if it.fixed != pass || it.node == NONE || !matches!(it.kind, DL_HIT | DL_TEXT | DL_IMAGE) {
                continue;
            }
            let yy = if it.fixed { y } else { y + scroll };
            if x >= it.x && x < it.x + it.w && yy >= it.y && yy < it.y + it.h {
                let mut n = it.node;
                while n != NONE && d.n(n).flags & NF_PSEUDO != 0 {
                    n = d.n(n).parent; // ::before/::after: o elemento
                }
                if n == NONE || !d.get(n).is_some() {
                    continue;
                }
                if it.kind == DL_HIT && d.n(n).cs.as_ref().is_some_and(|s| !s.visibility) {
                    continue;
                }
                return n;
            }
        }
    }
    NONE
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lay(html: &str, w: i32) -> (Doc, DList) {
        let mut d = crate::dom::parse_html(html, "https://x.test/");
        let st = d.find(d.root, "style");
        if st != NONE {
            let src = d.text_of(st);
            d.sheets.push(std::rc::Rc::new(crate::css::parse_sheet(&src, 1)));
            d.sheets_gen += 1;
        }
        crate::css::style_doc(&mut d, w, 600);
        let mut dl = DList::default();
        layout_doc(&mut d, &mut dl, w, 600);
        (d, dl)
    }
    #[test]
    fn blocks_and_text() {
        let (d, dl) = lay("<!doctype html><body style='margin:0'><div id=a style='height:50px'></div><p id=b>Ola mundo</p></body>", 400);
        let a = d.by_id(d.root, "a");
        let b = d.by_id(d.root, "b");
        assert_eq!((d.n(a).by, d.n(a).bh, d.n(a).bw), (0, 50, 400));
        assert!(d.n(b).by >= 50);
        assert!(dl.it.iter().any(|i| i.kind == DL_TEXT && i.s == "Ola"));
    }
    #[test]
    fn margin_collapsing() {
        // valores conferidos no Chrome (getBoundingClientRect)
        let (d, _) = lay(
            "<!doctype html><body style='margin:0'>\
             <div id=a style='margin-top:10px'><div id=a1 style='margin-top:30px;height:5px'></div></div>\
             <div id=b style='margin-bottom:20px;height:5px'></div>\
             <div id=e style='margin:24px 0'></div>\
             <div id=c style='margin-top:-8px;height:5px'></div>\
             <div id=p style='padding-top:1px'><div id=p1 style='margin-top:12px;height:5px'></div></div>\
             <div id=f style='overflow:hidden'><div id=f1 style='margin:7px 0;height:5px'></div></div>\
             <div id=z style='height:5px'></div></body>",
            400,
        );
        let y = |id: &str| {
            let n = d.by_id(d.root, id);
            (d.n(n).by, d.n(n).bh)
        };
        // pai e primeiro filho: max(10, 30); o pai comeca junto do filho
        assert_eq!(y("a"), (30, 5));
        assert_eq!(y("a1"), (30, 5));
        assert_eq!(y("b"), (35, 5));
        // vazio atravessado: 20 (b) | 24 | 24 | -8 (c) -> 24 - 8 = 16
        assert_eq!(y("c"), (40 + 16, 5));
        // padding separa pai e filho
        assert_eq!(y("p"), (61, 18));
        assert_eq!(y("p1"), (74, 5));
        // overflow:hidden cria contexto: as margens do filho ficam dentro
        assert_eq!(y("f"), (79, 19));
        assert_eq!(y("f1"), (86, 5));
        assert_eq!(y("z").0, 98);
    }
    #[test]
    fn flex_row() {
        let (d, _) = lay(
            "<!doctype html><body style='margin:0'><div style='display:flex;width:300px'><div id=x style='flex:1'>a</div><div id=y style='width:100px'>b</div></div></body>",
            400,
        );
        let (x, y) = (d.by_id(d.root, "x"), d.by_id(d.root, "y"));
        assert_eq!(d.n(x).bw, 200);
        assert_eq!(d.n(y).bx, 200);
    }
    #[test]
    fn grid_cols() {
        let (d, _) = lay(
            "<!doctype html><body style='margin:0'><div style='display:grid;grid-template-columns:1fr 2fr;width:300px'><i id=p style='display:block'>a</i><i id=q style='display:block'>b</i></div></body>",
            400,
        );
        let (p, q) = (d.by_id(d.root, "p"), d.by_id(d.root, "q"));
        assert_eq!(d.n(p).bw, 100);
        assert_eq!((d.n(q).bx, d.n(q).bw), (100, 200));
    }
    #[test]
    fn grid_span_over_fr_leaves_auto_alone() {
        // cabecalho da globo.com: 1fr auto 1fr, e uma barra em toda a largura
        let (d, _) = lay(
            "<!doctype html><body style='margin:0'><div style='display:grid;grid-template-columns:1fr auto 1fr;width:600px'>\
             <i id=a style='display:block'>a</i><i id=l style='display:block;width:100px'>logo</i><i id=b style='display:block'>b</i>\
             <i id=w style='display:block;grid-column:1/4;width:580px'>barra</i></div></body>",
            800,
        );
        let (a, l, b) = (d.by_id(d.root, "a"), d.by_id(d.root, "l"), d.by_id(d.root, "b"));
        assert_eq!((d.n(l).bx, d.n(l).bw), (250, 100));
        assert_eq!((d.n(a).bw, d.n(b).bx), (250, 350));
    }
    #[test]
    fn table_and_float() {
        let (d, _) = lay(
            "<!doctype html><body style='margin:0'><table style='border-spacing:0'><tr><td id=c1 style='width:100px;padding:0'>a</td><td id=c2 style='padding:0'>bb</td></tr></table><div id=f style='float:right;width:50px;height:20px'></div></body>",
            400,
        );
        let (c1, c2, f) = (d.by_id(d.root, "c1"), d.by_id(d.root, "c2"), d.by_id(d.root, "f"));
        assert!(d.n(c2).bx >= d.n(c1).bx + 100);
        assert_eq!(d.n(f).bx, 350);
    }
    #[test]
    fn letter_spacing_counts_every_char() {
        // Chrome (Arial 56px, "Reforma tributaria"): 448 sem; 393 com -.055em (-3,08px por letra)
        let (d, _) = lay(
            "<!doctype html><body style='margin:0;font:56px Arial'><div><span id=n>Reforma tributaria</span></div>\
             <div><span id=a style='letter-spacing:-.055em'>Reforma tributaria</span></div>\
             <div><span id=p style='white-space:pre;letter-spacing:-3.08px'>Reforma tributaria</span></div></body>",
            1000,
        );
        let w = |id: &str| d.n(d.by_id(d.root, id)).bw;
        let (n, a, p) = (w("n"), w("a"), w("p"));
        // -3,08 * 18 = -55,4
        assert!((n - a - 55).abs() <= 1, "sem {n} com {a}");
        assert_eq!(a, p);
    }
    #[test]
    fn flex_resolves_like_chrome() {
        // conferido no Chrome: flex:1 parte de base 0 (larguras iguais); o separador
        // de 100% fecha a linha; min/max congelam; fatores < 1 nao enchem a linha
        let (d, _) = lay(
            "<!doctype html><style>body{margin:0;font:16px Arial}.row{display:flex;flex-wrap:wrap;width:1118px}\
             .w{flex:1;height:20px}.w2{margin:0 24px}.sep{flex:0 0 100%;height:1px}.r2{display:flex;width:300px}.r2 div{height:10px}</style>\
             <div class=row><div class=w id=a>curto</div><div class='w w2' id=b>um texto bem mais comprido aqui</div><div class=w id=c>medio texto</div>\
             <span class=sep></span><div class=w id=d>quarto item longo</div><div class='w w2' id=e>quinto</div><div class=w id=f>sexto</div></div>\
             <div class=r2><div id=g style='flex:1 1 0;min-width:200px'>x</div><div id=h style='flex:1 1 0'>y</div><div id=i style='flex:0.5'>z</div></div>\
             <div class=r2><div id=j style='width:250px'>a</div><div id=k style='width:250px'>b</div><div id=l style='width:100px;flex-shrink:0'>c</div></div>\
             <div class=r2><div id=m style='flex:0.25'>a</div><div id=o style='flex:0.25'>b</div></div>",
            1190,
        );
        let b = |id: &str| {
            let n = d.n(d.by_id(d.root, id));
            (n.bx, n.by, n.bw)
        };
        let near = |id: &str, x: i32, y: i32, w: i32| {
            let (bx, by, bw) = b(id);
            assert!((bx - x).abs() <= 1 && by == y && (bw - w).abs() <= 1, "{id}: ({bx},{by},{bw}) != ({x},{y},{w})");
        };
        near("a", 0, 0, 357);
        near("b", 381, 0, 357);
        near("c", 761, 0, 357);
        near("d", 0, 21, 357);
        near("e", 381, 21, 357);
        near("g", 0, 41, 200);
        near("h", 200, 41, 67);
        near("i", 267, 41, 33);
        near("j", 0, 51, 100);
        near("k", 100, 51, 100);
        near("l", 200, 51, 100);
        near("m", 0, 61, 75);
        near("o", 75, 61, 75);
    }
    #[test]
    fn inherit_keywords_and_pct_inline_block() {
        // html{box-sizing:border-box} *{box-sizing:inherit}; inline-block width:100% num item flex
        // (padrao do globo): o item mede pelo conteudo e o h2 nao passa dele
        let (d, _) = lay(
            "<!doctype html><style>html{box-sizing:border-box}*{box-sizing:inherit}body{margin:0;font:16px Arial}\
             .p{display:inline-flex;align-items:center;width:600px}h2{display:inline-block;width:100%;padding-left:12px;margin:0;font-size:16px}\
             #u{letter-spacing:2px}#u i{letter-spacing:unset}</style>\
             <div class=p><a id=a style='display:block'><h2 id=h>Curto</h2></a></div><p id=u><i id=i>x</i></p>",
            800,
        );
        let n = |id: &str| d.n(d.by_id(d.root, id));
        assert!(n("h").cs.as_ref().unwrap().box_border);
        let (aw, hw) = (n("a").bw, n("h").bw);
        assert!(aw < 100, "a encolhe para o conteudo: {aw}");
        assert_eq!(aw, hw);
        assert_eq!(n("i").cs.as_ref().unwrap().letter_spacing, 2 * 64, "unset herda em propriedade herdada");
    }
    #[test]
    fn flex_grow_item_keeps_max_content() {
        // ol inline-block > li flex width:100% > .post{flex:1}: o ol ocupa a linha (Chrome)
        let (d, _) = lay(
            "<!doctype html><style>body{margin:0;font:16px Arial}#c{width:340px}ol{display:inline-block;margin:0;padding:0}\
             li{display:flex;width:100%}.p{flex:1}</style>\
             <div id=c><ol id=o><li><div class=p id=p>um titulo de noticia bem comprido que quebra em duas linhas</div></li></ol></div>",
            800,
        );
        let n = |id: &str| d.n(d.by_id(d.root, id));
        assert_eq!(n("o").bw, 340);
        assert_eq!(n("p").bw, 340);
    }
    #[test]
    fn line_clamp_cuts_lines() {
        let (d, dl) = lay(
            "<!doctype html><style>body{margin:0;font:16px/20px Arial}h2{margin:0;font-size:16px;display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;overflow:hidden;width:100px}</style>\
             <h2 id=h>um dois tres quatro cinco seis sete oito nove dez onze doze</h2><p id=p style='margin:0'>fim</p>",
            800,
        );
        let n = |id: &str| d.n(d.by_id(d.root, id));
        assert_eq!(n("h").cs.as_ref().unwrap().display, crate::css::D_BLOCK);
        assert_eq!(n("h").bh, 40);
        assert_eq!(n("p").by, 40);
        assert!(!dl.it.iter().any(|i| i.kind == DL_TEXT && i.s == "doze"), "linha cortada nao e pintada");
    }
    #[test]
    fn min_mixing_pct_and_px() {
        let (d, _) = lay(
            "<!doctype html><style>body{margin:0}#a{width:min(100%, 1280px);height:5px}#b{width:max(50%, 100px);height:5px}\
             #c{width:calc(min(100%, 300px));height:5px}#e{width:calc(min(100%, 300px) - 10px);height:5px}</style>\
             <div id=a></div><div id=b></div><div id=c></div><div id=e></div>",
            1190,
        );
        let w = |id: &str| d.n(d.by_id(d.root, id)).bw;
        assert_eq!(w("a"), 1190);
        assert_eq!(w("b"), 595);
        assert_eq!(w("c"), 300);
        assert_eq!(w("e"), 290);
    }
    #[test]
    fn webkit_center_centers_blocks() {
        // <center><table width=85%> do HN: no Chrome a tabela fica centralizada
        let (d, _) = lay(
            "<!doctype html><body style='margin:0'><center><table id=t width=50%><tr><td>x</td></tr></table></center>\
             <div align=center><div id=b style='width:100px;height:5px'></div></div>",
            1000,
        );
        let n = |id: &str| d.n(d.by_id(d.root, id));
        assert_eq!(n("t").bx, 250);
        assert_eq!(n("b").bx, 450);
    }
    #[test]
    fn width_content_keywords() {
        let (d, _) = lay(
            "<!doctype html><style>body{margin:0;font:16px Arial}#m{width:max-content;display:grid;grid-auto-flow:column}\
             #m div{width:600px;height:5px}#f{width:fit-content}#n{width:100%;width:min-content}</style>\
             <div id=m><div></div><div></div><div></div></div><div id=f>ab</div><div id=n>aaa bbb</div>",
            1000,
        );
        let n = |id: &str| d.n(d.by_id(d.root, id));
        assert_eq!(n("m").bw, 1800, "max-content passa do bloco");
        assert!(n("f").bw < 40);
        assert!(n("n").bw < 50);
    }
    #[test]
    fn sup_shifts_descendants() {
        // <sup><a>[1]</a></sup> (referencias da Wikipedia): o texto do <a> tambem sobe
        let (_, dl) = lay("<!doctype html><body style='margin:0;font:16px Arial'><p>texto<sup><a href=#>[1]</a></sup></p></body>", 400);
        let y = |t: &str| dl.it.iter().find(|i| i.kind == DL_TEXT && i.s.contains(t)).map(|i| i.y).unwrap();
        assert!(y("[1]") < y("texto"), "{} {}", y("[1]"), y("texto"));
    }
    #[test]
    fn grid_rows_direct_layout() {
        // linha com 2 itens: o grande vai direto; o lateral mais alto obriga a refazer (stretch)
        let (d, dl) = lay(
            "<!doctype html><style>body{margin:0}.g{display:grid;grid-template-columns:100px minmax(0,1fr)}</style>\
             <div class=g id=g1><div id=s1 style='height:10px'></div><div id=c1><p style='margin:0;height:50px'>a</p><p style='margin:0;height:50px'>b</p></div></div>\
             <div class=g id=g2><div id=s2 style='height:300px'></div><div id=c2 style='background:red'><p style='margin:0;height:50px'>c</p></div></div>",
            600,
        );
        let b = |id: &str| {
            let n = d.n(d.by_id(d.root, id));
            (n.bx, n.by, n.bw, n.bh)
        };
        assert_eq!(b("c1"), (100, 0, 500, 100));
        assert_eq!(b("s1"), (0, 0, 100, 10));
        assert_eq!(b("g2"), (0, 100, 600, 300));
        assert_eq!(b("c2"), (100, 100, 500, 300), "esticado ate a altura da linha");
        // sem itens duplicados na display list depois de desfazer
        assert_eq!(dl.it.iter().filter(|i| i.kind == DL_TEXT && i.s == "c").count(), 1);
    }
    #[test]
    fn svg_flex_item_shrinks_to_zero() {
        // globo: .header-search__icon.--close{display:flex;width:0} > svg{width:22px} -> 0 no Chrome
        let (d, _) = lay(
            "<!doctype html><body style='margin:0'><div style='display:flex;width:0'><svg id=s style='width:22px;height:22px' viewBox='0 0 10 10'></svg></div>\
             <div style='display:flex;width:0'><svg id=t width=22 height=22 style='width:22px'></svg></div>",
            400,
        );
        assert_eq!(d.n(d.by_id(d.root, "s")).bw, 0);
        assert_eq!(d.n(d.by_id(d.root, "t")).bw, 22);
    }
}
