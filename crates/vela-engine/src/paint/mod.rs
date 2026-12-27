//! Display list -> pixels da janela, com rolagem e recortes (porte de paint.c).

pub mod gradient;
pub mod image;

use crate::dom::{NodeId, NONE};
use crate::gfx::{Fb, Rect};
use crate::text::font::{self, FontId};
use std::rc::Rc;

pub const DL_RECT: u8 = 0;
pub const DL_BORDER: u8 = 1;
pub const DL_TEXT: u8 = 2;
pub const DL_IMAGE: u8 = 3;
pub const DL_CLIP: u8 = 4;
pub const DL_UNCLIP: u8 = 5;
pub const DL_HIT: u8 = 6;
pub const DL_CARET: u8 = 7;
pub const DL_BGIMAGE: u8 = 8;
pub const DL_MASK: u8 = 9;
pub const DL_GRAD: u8 = 10;

#[derive(Clone, Default)]
pub struct DItem {
    pub kind: u8,
    pub alpha: u8,
    /// nao rola com a pagina
    pub fixed: bool,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub color: u32,
    pub radius: i16,
    pub font: FontId,
    pub s: String,
    pub node: NodeId,
    pub bw: [u8; 4],
    pub bc: [u32; 4],
    pub img: Option<image::ImgRef>,
    /// texto: letter-spacing (px)
    pub ls: i16,
    /// DL_BGIMAGE/DL_MASK: origem e tamanho do ladrilho, repeticao
    pub ix: i32,
    pub iy: i32,
    pub iw: i32,
    pub ih: i32,
    pub rep: u8,
    pub grad: Option<Rc<gradient::Grad>>,
}

#[derive(Default)]
pub struct DList {
    pub it: Vec<DItem>,
    pub width: i32,
    pub height: i32,
    pub bg: u32,
    pub bg_node: NodeId,
}
impl DList {
    pub fn clear(&mut self) {
        self.it.clear();
        self.width = 0;
        self.height = 0;
        self.bg = 0;
        self.bg_node = NONE;
    }
}

fn border(fb: &mut Fb, d: &DItem, x: i32, y: i32) {
    let same_w = d.bw.iter().all(|&b| b == d.bw[0]);
    let same_c = d.bc.iter().all(|&c| c == d.bc[0]);
    if d.radius > 0 && same_w && same_c {
        let r = (d.radius as i32).min(d.h / 2).min(d.w / 2);
        fb.round_border_w(Rect { x, y, w: d.w, h: d.h }, r, d.bw[0] as i32, d.bc[0] & 0xFFFFFF, d.bc[0] >> 24);
        return;
    }
    let (t, r, b, l) = (d.bw[0] as i32, d.bw[1] as i32, d.bw[2] as i32, d.bw[3] as i32);
    let f = |fb: &mut Fb, rc: Rect, c: u32| fb.fill_a(rc, c & 0xFFFFFF, c >> 24);
    if t > 0 {
        f(fb, Rect { x, y, w: d.w, h: t }, d.bc[0]);
    }
    if b > 0 {
        f(fb, Rect { x, y: y + d.h - b, w: d.w, h: b }, d.bc[2]);
    }
    if l > 0 {
        f(fb, Rect { x, y: y + t, w: l, h: d.h - t - b }, d.bc[3]);
    }
    if r > 0 {
        f(fb, Rect { x: x + d.w - r, y: y + t, w: r, h: d.h - t - b }, d.bc[1]);
    }
}

/// Pinta a pagina na area `view` da janela, so dentro de `clip`.
pub fn paint(fb: &mut Fb, dl: &DList, view: Rect, clip: Rect, scroll: i32, page_bg: u32) {
    let (ox, oy) = (view.x, view.y); // origem da pagina na janela
    let view = view.and(clip); // passa a ser so a area repintada
    let saved = fb.clip;
    fb.set_clip(view);
    let vclip = fb.clip;
    fb.fill(vclip, page_bg & 0xFFFFFF);
    // 2 passadas: o conteudo que rola, depois os position:fixed por cima
    for pass in [false, true] {
        let mut clips: Vec<Rect> = Vec::new();
        let mut cur = vclip;
        fb.clip = cur;
        for d in &dl.it {
            if d.fixed != pass {
                continue;
            }
            let x = ox + d.x;
            let y = oy + d.y - if d.fixed { 0 } else { scroll };
            match d.kind {
                DL_CLIP => {
                    if clips.len() < 32 {
                        clips.push(cur);
                    }
                    cur = cur.and(Rect { x, y, w: d.w, h: d.h });
                    fb.clip = cur;
                    continue;
                }
                DL_UNCLIP => {
                    if let Some(c) = clips.pop() {
                        cur = c;
                    }
                    fb.clip = cur;
                    continue;
                }
                DL_HIT => continue,
                _ => {}
            }
            // fora da area visivel
            if y > cur.y + cur.h || y + d.h < cur.y || x > cur.x + cur.w || x + d.w < cur.x {
                continue;
            }
            match d.kind {
                DL_RECT => {
                    let a = d.color >> 24;
                    if a == 0 {
                        continue;
                    }
                    let rc = Rect { x, y, w: d.w, h: d.h };
                    if d.radius > 0 {
                        let r = (d.radius as i32).min(d.h / 2).min(d.w / 2);
                        fb.round_rect_a(rc, r, d.color & 0xFFFFFF, a);
                    } else {
                        fb.fill_a(rc, d.color & 0xFFFFFF, a);
                    }
                }
                DL_BORDER => border(fb, d, x, y),
                DL_TEXT => font::draw(fb, d.font, x, y + font::ascent(d.font), &d.s, d.color, d.ls as i32),
                DL_IMAGE => {
                    if let Some(im) = &d.img {
                        image::draw(fb, im, Rect { x, y, w: d.w, h: d.h }, d.alpha, d.radius == 1);
                    }
                }
                DL_GRAD => {
                    if let Some(g) = &d.grad {
                        gradient::draw(fb, g, Rect { x, y, w: d.w, h: d.h }, d.radius as i32, d.alpha);
                    }
                }
                DL_BGIMAGE | DL_MASK => {
                    if let Some(im) = &d.img {
                        image::draw_tiled(
                            fb,
                            im,
                            Rect { x, y, w: d.w, h: d.h },
                            x + d.ix,
                            y + d.iy,
                            d.iw,
                            d.ih,
                            d.rep,
                            d.alpha,
                            d.kind == DL_MASK,
                            d.color,
                        );
                    }
                }
                DL_CARET => fb.fill(Rect { x, y, w: 1, h: d.h }, d.color & 0xFFFFFF),
                _ => {}
            }
        }
    }
    fb.clip = saved;
}
