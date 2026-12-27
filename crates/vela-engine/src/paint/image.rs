//! Imagens das paginas (porte de image.c): PNG, JPEG, GIF, WebP, BMP, ICO
//! (crate `image`) e SVG (resvg).
//!
//! `get` poe a imagem na fila; ela e baixada e decodificada no pool e,
//! quando chega, `pump` avisa para refazer o layout. Cada aba tem o seu
//! conjunto (`ImageSet`); entregas atrasadas de uma aba em segundo plano
//! caem no conjunto certo, e as de um conjunto ja descartado sao ignoradas.

use crate::dom::{Doc, NodeId, N_ELEM, N_TEXT};
use crate::gfx::{mix, Fb, Rect};
use crate::net::{self, Fetch, Owner, ResourceType};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicUsize, Ordering};

const MAX_IMAGES: usize = 120;
const MAX_PIXELS: i64 = 1024 * 1024;
/// pixels de todas as imagens, de todas as abas
const BUDGET: usize = 96 * 1024 * 1024;
static USED: AtomicUsize = AtomicUsize::new(0);

fn budget_take(bytes: usize) -> bool {
    let mut cur = USED.load(Ordering::Acquire);
    loop {
        if cur + bytes > BUDGET {
            return false;
        }
        match USED.compare_exchange_weak(cur, cur + bytes, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return true,
            Err(c) => cur = c,
        }
    }
}

/// Pixels ARGB decodificados (devolvem o orcamento ao sair).
pub struct Pixels {
    /// tamanho intrinseco
    pub w: i32,
    pub h: i32,
    /// tamanho guardado (pode ser reduzido)
    pub pw: i32,
    pub ph: i32,
    pub px: Vec<u32>,
}
impl Drop for Pixels {
    fn drop(&mut self) {
        USED.fetch_sub(self.px.len() * 4, Ordering::AcqRel);
    }
}
impl Pixels {
    fn new(w: i32, h: i32, pw: i32, ph: i32, px: Vec<u32>) -> Option<Pixels> {
        if !budget_take(px.len() * 4) {
            return None;
        }
        Some(Pixels { w, h, pw, ph, px })
    }
}

pub struct Image {
    pub url: String,
    /// 0 pendente, 1 ok, 2 erro
    pub state: Cell<u8>,
    pub pix: RefCell<Option<Pixels>>,
}
pub type ImgRef = Rc<Image>;
impl Image {
    pub fn ready(&self) -> bool {
        self.state.get() == 1
    }
    /// Tamanho intrinseco (0,0 enquanto nao carregou).
    pub fn size(&self) -> (i32, i32) {
        self.pix.borrow().as_ref().map(|p| (p.w, p.h)).unwrap_or((0, 0))
    }
}

#[derive(Default)]
pub struct ImageSet {
    map: HashMap<String, ImgRef>,
    order: Vec<ImgRef>,
    inflight: i32,
    changed: bool,
    finished: u32,
    /// documento de topo (Shield/SameSite)
    pub top: String,
    pub owner: Option<Owner>,
}
pub type SetRef = Rc<RefCell<ImageSet>>;

thread_local! {
    static CUR: RefCell<SetRef> = RefCell::new(Rc::new(RefCell::new(ImageSet::default())));
}

pub fn set_new() -> SetRef {
    Rc::new(RefCell::new(ImageSet::default()))
}
/// Torna `s` o conjunto ativo; devolve o anterior.
pub fn set_swap(s: SetRef) -> SetRef {
    CUR.with(|c| std::mem::replace(&mut *c.borrow_mut(), s))
}
pub fn current() -> SetRef {
    CUR.with(|c| c.borrow().clone())
}
pub fn set_top(top: &str) {
    current().borrow_mut().top = top.to_string();
}

fn finish(set: &Weak<RefCell<ImageSet>>, im: &ImgRef, pix: Option<Pixels>) {
    let ok = pix.is_some();
    *im.pix.borrow_mut() = pix;
    im.state.set(if ok { 1 } else { 2 });
    if let Some(s) = set.upgrade() {
        let mut s = s.borrow_mut();
        s.inflight -= 1;
        s.finished += 1;
        if ok {
            s.changed = true;
        }
    }
}

fn start(set: &SetRef, im: ImgRef) {
    let (top, owner) = {
        let mut s = set.borrow_mut();
        s.inflight += 1;
        (s.top.clone(), s.owner)
    };
    let w = Rc::downgrade(set);
    let url = im.url.clone();
    if crate::util::istarts(&url, "data:") {
        let src = im.url.clone();
        net::spawn(false, None, move || crate::util::data_url(&src).and_then(|(_, b)| decode(&b)), move |r| finish(&w, &im, r.flatten()));
        return;
    }
    net::fetch(
        Fetch::get(&url, if top.is_empty() { None } else { Some(&top) }, ResourceType::Image),
        false,
        owner,
        |r| if r.status == 200 && r.body.len() < 8 << 20 { decode(&r.body) } else { None },
        move |r| finish(&w, &im, r.flatten()),
    );
}

/// A imagem da URL (entra na fila se nova). None se a URL nao serve ou ha imagens demais.
pub fn get(url: &str) -> Option<ImgRef> {
    let set = current();
    let data = crate::util::istarts(url, "data:");
    if !data && !crate::util::istarts(url, "http://") && !crate::util::istarts(url, "https://") {
        return None;
    }
    // data: a chave e um hash do conteudo (a URL pode ser enorme)
    let key = if data { format!("data:#{:08x}:{}", crate::util::hash_str(url.as_bytes()), url.len()) } else { url.to_string() };
    if let Some(im) = set.borrow().map.get(&key) {
        return Some(im.clone());
    }
    if set.borrow().map.len() >= if data { MAX_IMAGES * 2 } else { MAX_IMAGES } {
        return None;
    }
    let im = Rc::new(Image { url: url.to_string(), state: Cell::new(0), pix: RefCell::new(None) });
    {
        let mut s = set.borrow_mut();
        s.map.insert(key, im.clone());
        s.order.push(im.clone());
    }
    start(&set, im.clone());
    Some(im)
}

/// `<svg>` inline (ja serializado), rasterizado num worker.
pub fn svg_inline(key: &str, svg: String, color: u32) -> Option<ImgRef> {
    let set = current();
    if let Some(im) = set.borrow().map.get(key) {
        return Some(im.clone());
    }
    if set.borrow().map.len() >= MAX_IMAGES * 2 {
        return None;
    }
    let im = Rc::new(Image { url: key.to_string(), state: Cell::new(0), pix: RefCell::new(None) });
    {
        let mut s = set.borrow_mut();
        s.map.insert(key.to_string(), im.clone());
        s.order.push(im.clone());
        s.inflight += 1;
    }
    let w = Rc::downgrade(&set);
    let im2 = im.clone();
    net::spawn(false, None, move || decode_svg(&svg, color), move |r| finish(&w, &im2, r.flatten()));
    Some(im)
}

pub fn pending() -> bool {
    current().borrow().inflight > 0
}
/// Alguma imagem chegou desde a ultima chamada? (refazer o layout)
pub fn pump() -> bool {
    std::mem::replace(&mut current().borrow_mut().changed, false)
}
pub fn finished() -> u32 {
    current().borrow().finished
}
/// Esquece as imagens do conjunto ativo (as em voo sao ignoradas na entrega).
pub fn reset() {
    let set = current();
    let mut s = set.borrow_mut();
    s.map.clear();
    s.order.clear();
    s.inflight = 0;
    s.changed = false;
}
/// Memoria de pixels do conjunto.
pub fn set_bytes(s: &SetRef) -> usize {
    s.borrow().order.iter().map(|im| im.pix.borrow().as_ref().map(|p| p.px.len() * 4).unwrap_or(0)).sum()
}
/// Pede de novo as que falharam (ex.: canceladas quando a aba navegou).
pub fn retry_failed() {
    let set = current();
    let failed: Vec<ImgRef> =
        set.borrow().order.iter().filter(|im| im.state.get() == 2 && crate::util::istarts(&im.url, "http")).cloned().collect();
    for im in failed {
        im.state.set(0);
        start(&set, im);
    }
}

// --------------------------------------------------------------- decodificar
fn is_svg(d: &[u8]) -> bool {
    let mut i = if d.starts_with(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 };
    while i < d.len() && crate::util::is_ws(d[i]) {
        i += 1;
    }
    let r = &d[i.min(d.len())..];
    if r.starts_with(b"<svg") {
        return true;
    }
    if r.starts_with(b"<?xml") || r.starts_with(b"<!--") || r.starts_with(b"<!DOC") {
        let lim = &d[..d.len().min(4096)];
        return lim.windows(4).any(|w| w == b"<svg");
    }
    false
}

/// Bytes de uma imagem -> pixels (roda num worker).
pub fn decode(data: &[u8]) -> Option<Pixels> {
    if is_svg(data) {
        // normaliza pelo DOM (mesmo caminho do SVG inline)
        let txt = String::from_utf8_lossy(data);
        let d = crate::dom::parse_html(&txt, "about:blank");
        let svg = d.find(d.root, "svg");
        if svg == crate::dom::NONE {
            return None;
        }
        let mut s = String::new();
        svg_serialize(&d, svg, &mut s);
        return decode_svg(&s, 0);
    }
    let reader = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().ok()?;
    let (w, h) = reader.into_dimensions().ok()?;
    let (w, h) = (w as i64, h as i64);
    if w <= 0 || h <= 0 || w * h > 2600 * 2600 {
        return None; // decodificar usa w*h*4 temporarios
    }
    let img = image::load_from_memory(data).ok()?.into_rgba8();
    let (w, h) = (img.width() as i64, img.height() as i64);
    // imagens enormes: reduz (vizinho mais proximo) para poupar memoria
    let mut step = 1;
    while (w / step) * (h / step) > MAX_PIXELS {
        step += 1;
    }
    let (ow, oh) = ((w / step).max(1), (h / step).max(1));
    let raw = img.as_raw();
    let mut px = Vec::with_capacity((ow * oh) as usize);
    for y in 0..oh {
        let row = (y * step * w * 4) as usize;
        for x in 0..ow {
            let p = &raw[row + (x * step * 4) as usize..][..4];
            px.push((p[3] as u32) << 24 | (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32);
        }
    }
    Pixels::new(w as i32, h as i32, ow as i32, oh as i32, px)
}

/// Rasteriza um SVG; `color` substitui currentColor.
pub fn decode_svg(src: &str, color: u32) -> Option<Pixels> {
    let txt = src.replace("currentColor", &format!("#{:06x}", color & 0xFFFFFF));
    let opt = resvg::usvg::Options { dpi: 96.0, ..Default::default() };
    let tree = resvg::usvg::Tree::from_str(&txt, &opt).ok()?;
    let sz = tree.size();
    let (w, h) = (sz.width(), sz.height());
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    // rasteriza em 2x (nitido quando ampliado), no maximo 1024 px
    let mut sc = 2.0f32;
    if w * sc > 1024.0 || h * sc > 1024.0 {
        sc = 1024.0 / w.max(h);
    }
    let pw = ((w * sc + 0.5) as u32).max(1);
    let ph = ((h * sc + 0.5) as u32).max(1);
    let mut pm = resvg::tiny_skia::Pixmap::new(pw, ph)?;
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(sc, sc), &mut pm.as_mut());
    // tiny-skia guarda RGBA pre-multiplicado
    let px = pm
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| {
            let a = p[3] as u32;
            if a == 0 {
                return 0;
            }
            let un = |c: u8| ((c as u32 * 255 + a / 2) / a).min(255);
            a << 24 | un(p[0]) << 16 | un(p[1]) << 8 | un(p[2])
        })
        .collect();
    Pixels::new((w + 0.5) as i32, (h + 0.5) as i32, pw as i32, ph as i32, px)
}

/// O parser HTML deixa os nomes minusculos; o SVG diferencia.
const SVG_NAMES: &[&str] = &[
    "viewBox",
    "preserveAspectRatio",
    "linearGradient",
    "radialGradient",
    "gradientUnits",
    "gradientTransform",
    "clipPath",
    "clipPathUnits",
    "spreadMethod",
    "stdDeviation",
    "textPath",
    "foreignObject",
    "patternUnits",
    "patternContentUnits",
    "patternTransform",
    "maskUnits",
    "maskContentUnits",
    "markerWidth",
    "markerHeight",
    "markerUnits",
    "refX",
    "refY",
    "xlink:href",
    "filterUnits",
    "primitiveUnits",
    "pathLength",
    "startOffset",
    "textLength",
    "lengthAdjust",
    "baseFrequency",
    "numOctaves",
    "feGaussianBlur",
    "feOffset",
    "feBlend",
    "feColorMatrix",
    "feComposite",
    "feFlood",
    "feMerge",
    "feMergeNode",
    "feMorphology",
    "feTurbulence",
    "feDropShadow",
    "feImage",
    "feTile",
    "feComponentTransfer",
    "feFuncA",
    "feFuncR",
    "feFuncG",
    "feFuncB",
    "feDisplacementMap",
    "feSpecularLighting",
    "feDiffuseLighting",
    "fePointLight",
    "feSpotLight",
    "feDistantLight",
    "feConvolveMatrix",
    "kernelMatrix",
    "tableValues",
    "flood-color",
    "stitchTiles",
    "edgeMode",
    "kernelUnitLength",
];
fn svg_name(out: &mut String, n: &str) {
    match SVG_NAMES.iter().find(|s| s.eq_ignore_ascii_case(n)) {
        Some(s) => out.push_str(s),
        None => out.push_str(n),
    }
}
fn esc(out: &mut String, v: &str, attr: bool) {
    for c in v.chars() {
        match c {
            '"' if attr => out.push_str("&quot;"),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            _ => out.push(c),
        }
    }
}
/// Serializa um `<svg>` do DOM restaurando a caixa dos nomes.
pub fn svg_serialize(d: &Doc, n: NodeId, out: &mut String) {
    let node = d.n(n);
    if node.typ == N_TEXT {
        esc(out, &node.text, false);
        return;
    }
    if node.typ != N_ELEM {
        return;
    }
    out.push('<');
    svg_name(out, node.tag);
    if node.tag == "svg" && d.attr(n, "xmlns").is_none() {
        out.push_str(" xmlns=\"http://www.w3.org/2000/svg\"");
    }
    if d.attr(n, "xmlns:xlink").is_none() && node.attrs.iter().any(|a| a.name.starts_with("xlink:")) {
        out.push_str(" xmlns:xlink=\"http://www.w3.org/1999/xlink\"");
    }
    for a in &node.attrs {
        out.push(' ');
        svg_name(out, a.name);
        out.push_str("=\"");
        esc(out, &a.value, true);
        out.push('"');
    }
    out.push('>');
    for c in d.children(n) {
        svg_serialize(d, c, out);
    }
    out.push_str("</");
    svg_name(out, node.tag);
    out.push('>');
}

// ------------------------------------------------------------------ desenhar
/// Fundo/mascara: ladrilhos de tw x th a partir de (ox, oy), repetidos
/// (rep: bit0 x, bit1 y), dentro de box. mask: a imagem so da o alfa.
#[allow(clippy::too_many_arguments)]
pub fn draw_tiled(fb: &mut Fb, im: &Image, bx: Rect, ox: i32, oy: i32, tw: i32, th: i32, rep: u8, alpha: u8, mask: bool, color: u32) {
    let pix = im.pix.borrow();
    let Some(p) = pix.as_ref() else { return };
    if tw <= 0 || th <= 0 || bx.w <= 0 || bx.h <= 0 {
        return;
    }
    let area = bx.and(fb.clip);
    if area.w <= 0 || area.h <= 0 {
        return;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (ox, oy, ox + tw, oy + th);
    if rep & 1 != 0 {
        if x0 > area.x {
            x0 -= ((x0 - area.x) / tw + 1) * tw;
        }
        x1 = area.x + area.w;
    }
    if rep & 2 != 0 {
        if y0 > area.y {
            y0 -= ((y0 - area.y) / th + 1) * th;
        }
        y1 = area.y + area.h;
    }
    // pula ladrilhos inteiros antes da area
    if rep & 1 != 0 && x0 + tw <= area.x {
        x0 += (area.x - x0) / tw * tw;
    }
    if rep & 2 != 0 && y0 + th <= area.y {
        y0 += (area.y - y0) / th * th;
    }
    let rgb = color & 0xFFFFFF;
    let ca = if mask { color >> 24 } else { 255 };
    let mut ty = y0;
    while ty < y1 {
        let mut tx = x0;
        while tx < x1 {
            let r = Rect { x: tx, y: ty, w: tw, h: th }.and(area);
            for y in r.y..r.y + r.h {
                let sy = ((y - ty) as i64 * p.ph as i64 / th as i64) as usize;
                let srow = &p.px[sy * p.pw as usize..][..p.pw as usize];
                for x in r.x..r.x + r.w {
                    let s = srow[((x - tx) as i64 * p.pw as i64 / tw as i64) as usize];
                    let mut a = s >> 24;
                    if mask {
                        a = a * ca / 255;
                    }
                    if alpha < 255 {
                        a = a * alpha as u32 / 255;
                    }
                    if a == 0 {
                        continue;
                    }
                    let c = if mask { rgb } else { s & 0xFFFFFF };
                    let i = fb.idx(x, y);
                    fb.px[i] = if a >= 255 { c } else { mix(fb.px[i], c, a) };
                }
            }
            if rep & 1 == 0 {
                break;
            }
            tx += tw;
        }
        if rep & 2 == 0 {
            break;
        }
        ty += th;
    }
}

/// Desenha esticada em dst; cover: recorta para preencher sem distorcer.
pub fn draw(fb: &mut Fb, im: &Image, dst: Rect, alpha: u8, cover: bool) {
    let pix = im.pix.borrow();
    let Some(p) = pix.as_ref() else { return };
    if dst.w <= 0 || dst.h <= 0 {
        return;
    }
    let (mut sx0, mut sy0, mut sw, mut sh) = (0i64, 0i64, p.pw as i64, p.ph as i64);
    if cover {
        if dst.w as i64 * sh > dst.h as i64 * sw {
            let nh = sw * dst.h as i64 / dst.w as i64;
            sy0 = (sh - nh) / 2;
            sh = nh;
        } else {
            let nw = sh * dst.w as i64 / dst.h as i64;
            sx0 = (sw - nw) / 2;
            sw = nw;
        }
        sw = sw.max(1);
        sh = sh.max(1);
    }
    let r = dst.and(fb.clip);
    for y in r.y..r.y + r.h {
        let sy = (sy0 + (y - dst.y) as i64 * sh / dst.h as i64).min(p.ph as i64 - 1) as usize;
        let srow = &p.px[sy * p.pw as usize..][..p.pw as usize];
        for x in r.x..r.x + r.w {
            let s = srow[(sx0 + (x - dst.x) as i64 * sw / dst.w as i64).min(p.pw as i64 - 1) as usize];
            let mut a = s >> 24;
            if alpha < 255 {
                a = a * alpha as u32 / 255;
            }
            if a == 0 {
                continue;
            }
            let i = fb.idx(x, y);
            fb.px[i] = if a >= 255 { s & 0xFFFFFF } else { mix(fb.px[i], s & 0xFFFFFF, a) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn svg_and_png() {
        let p = decode_svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="8"><rect width="10" height="8" fill="currentColor"/></svg>"#,
            0xFF0000,
        )
        .unwrap();
        assert_eq!((p.w, p.h, p.pw, p.ph), (10, 8, 20, 16));
        assert_eq!(p.px[0], 0xFFFF0000);
        // PNG 1x1 vermelho
        let png =
            crate::util::base64_decode(b"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==");
        let p = decode(&png).unwrap();
        assert_eq!((p.w, p.h), (1, 1));
        // SVG pelo DOM (nomes minusculos restaurados)
        let p = decode(br#"<svg viewbox="0 0 4 4" width="4" height="4"><lineargradient id="g"><stop offset="0" stop-color="red"/></lineargradient><rect width="4" height="4" fill="url(#g)"/></svg>"#).unwrap();
        assert_eq!(p.w, 4);
        assert_eq!(p.px[0] >> 24, 255);
    }
}
