//! Geometria, mistura de cores e o framebuffer com as primitivas de desenho
//! (retangulos arredondados, circulos e linhas com antisserrilhado por campo
//! de distancia). Portado de pulsar.h + host_gfx.c.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[inline]
pub const fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect { x, y, w, h }
}

impl Rect {
    #[inline]
    pub fn has(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    pub fn and(&self, b: Rect) -> Rect {
        let x0 = self.x.max(b.x);
        let y0 = self.y.max(b.y);
        let x1 = (self.x + self.w).min(b.x + b.w);
        let y1 = (self.y + self.h).min(b.y + b.h);
        Rect { x: x0, y: y0, w: (x1 - x0).max(0), h: (y1 - y0).max(0) }
    }
    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
}

/// Mistura 0xRRGGBB com alfa 0..255, canal por canal.
#[inline]
pub fn mix(dst: u32, src: u32, a: u32) -> u32 {
    if a >= 255 {
        return src & 0xFFFFFF;
    }
    if a == 0 {
        return dst & 0xFFFFFF;
    }
    let a = a + (a >> 7);
    let rb = (((src & 0xFF00FF) * a + (dst & 0xFF00FF) * (256 - a)) >> 8) & 0xFF00FF;
    let g = (((src & 0x00FF00) * a + (dst & 0x00FF00) * (256 - a)) >> 8) & 0x00FF00;
    rb | g
}

/// Uma vista sobre pixels 0x00RRGGBB; `clip` limita todo desenho.
pub struct Fb<'a> {
    pub px: &'a mut [u32],
    pub w: i32,
    pub h: i32,
    pub stride: i32,
    pub clip: Rect,
}

impl<'a> Fb<'a> {
    pub fn new(px: &'a mut [u32], w: i32, h: i32) -> Self {
        Fb { px, w, h, stride: w, clip: rect(0, 0, w, h) }
    }
    pub fn set_clip(&mut self, r: Rect) {
        self.clip = r.and(rect(0, 0, self.w, self.h));
    }
    #[inline]
    pub fn idx(&self, x: i32, y: i32) -> usize {
        y as usize * self.stride as usize + x as usize
    }
    #[inline]
    pub fn get(&self, x: i32, y: i32) -> u32 {
        self.px[self.idx(x, y)]
    }
    /// Mistura um pixel (ja dentro do recorte).
    #[inline]
    pub fn blend(&mut self, x: i32, y: i32, rgb: u32, a: u32) {
        let i = self.idx(x, y);
        self.px[i] = mix(self.px[i], rgb, a);
    }
    #[inline]
    pub fn put(&mut self, x: i32, y: i32, rgb: u32) {
        let i = self.idx(x, y);
        self.px[i] = rgb & 0xFFFFFF;
    }

    pub fn fill(&mut self, r: Rect, rgb: u32) {
        let r = r.and(self.clip);
        if r.is_empty() {
            return;
        }
        for y in r.y..r.y + r.h {
            let s = self.idx(r.x, y);
            self.px[s..s + r.w as usize].fill(rgb & 0xFFFFFF);
        }
    }
    pub fn fill_a(&mut self, r: Rect, rgb: u32, alpha: u32) {
        if alpha >= 255 {
            return self.fill(r, rgb);
        }
        if alpha == 0 {
            return;
        }
        let r = r.and(self.clip);
        for y in r.y..r.y + r.h {
            let s = self.idx(r.x, y);
            for p in &mut self.px[s..s + r.w as usize] {
                *p = mix(*p, rgb, alpha);
            }
        }
    }
    pub fn hline(&mut self, x: i32, y: i32, w: i32, rgb: u32, alpha: u32) {
        self.fill_a(rect(x, y, w, 1), rgb, alpha);
    }

    /// Pinta `bx` com cobertura dada pela funcao de distancia (negativa dentro).
    fn sdf_paint(&mut self, bx: Rect, f: impl Fn(f32, f32) -> f32, rgb: u32, alpha: u32, band: f32) {
        let r = bx.and(self.clip);
        for y in r.y..r.y + r.h {
            for x in r.x..r.x + r.w {
                let d = f(x as f32 + 0.5, y as f32 + 0.5);
                let c = if band > 0.0 { (0.5 - d).clamp(0.0, 1.0) - (0.5 - (d + band)).clamp(0.0, 1.0) } else { (0.5 - d).clamp(0.0, 1.0) };
                if c <= 0.0 {
                    continue;
                }
                self.blend(x, y, rgb, (c * alpha as f32 + 0.5) as u32);
            }
        }
    }

    pub fn round_rect_a(&mut self, r: Rect, radius: i32, rgb: u32, alpha: u32) {
        if radius <= 0 {
            return self.fill_a(r, rgb, alpha);
        }
        let q = rr_of(r, radius);
        self.sdf_paint(r, move |x, y| q.sdf(x, y), rgb, alpha, 0.0);
    }
    pub fn round_rect(&mut self, r: Rect, radius: i32, rgb: u32) {
        self.round_rect_a(r, radius, rgb, 255)
    }
    pub fn round_border(&mut self, r: Rect, radius: i32, rgb: u32, alpha: u32) {
        self.round_border_w(r, radius, 1, rgb, alpha)
    }
    /// borda arredondada de espessura `w` (faixa interna da caixa), numa passada so
    pub fn round_border_w(&mut self, r: Rect, radius: i32, w: i32, rgb: u32, alpha: u32) {
        let q = rr_of(r, radius);
        self.sdf_paint(r, move |x, y| q.sdf(x, y), rgb, alpha, w as f32);
    }
    pub fn disc(&mut self, cx: i32, cy: i32, radius: i32, rgb: u32, alpha: u32) {
        let (fx, fy, fr) = (cx as f32 + 0.5, cy as f32 + 0.5, radius as f32);
        self.sdf_paint(
            rect(cx - radius - 1, cy - radius - 1, 2 * radius + 3, 2 * radius + 3),
            move |x, y| ((x - fx) * (x - fx) + (y - fy) * (y - fy)).sqrt() - fr,
            rgb,
            alpha,
            0.0,
        );
    }
    pub fn ring(&mut self, cx: i32, cy: i32, radius: i32, thick: i32, rgb: u32, alpha: u32) {
        let (fx, fy, fr) = (cx as f32 + 0.5, cy as f32 + 0.5, radius as f32);
        self.sdf_paint(
            rect(cx - radius - 1, cy - radius - 1, 2 * radius + 3, 2 * radius + 3),
            move |x, y| ((x - fx) * (x - fx) + (y - fy) * (y - fy)).sqrt() - fr,
            rgb,
            alpha,
            thick as f32,
        );
    }
    #[allow(clippy::too_many_arguments)]
    pub fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, width: i32, rgb: u32, alpha: u32) {
        let (ax, ay, bx, by, hw) = (x0 as f32 + 0.5, y0 as f32 + 0.5, x1 as f32 + 0.5, y1 as f32 + 0.5, width as f32 / 2.0);
        let m = width + 2;
        let (lx, ly) = (x0.min(x1) - m, y0.min(y1) - m);
        let (hx, hy) = (x0.max(x1) + m, y0.max(y1) + m);
        self.sdf_paint(
            rect(lx, ly, hx - lx, hy - ly),
            move |x, y| {
                let (px, py, dx, dy) = (x - ax, y - ay, bx - ax, by - ay);
                let l2 = dx * dx + dy * dy;
                let t = if l2 > 0.0 { ((px * dx + py * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
                let (ex, ey) = (px - dx * t, py - dy * t);
                (ex * ex + ey * ey).sqrt() - hw
            },
            rgb,
            alpha,
            0.0,
        );
    }
}

#[derive(Clone, Copy)]
struct RR {
    cx: f32,
    cy: f32,
    hx: f32,
    hy: f32,
    r: f32,
}
impl RR {
    #[inline]
    fn sdf(&self, x: f32, y: f32) -> f32 {
        let dx = (x - self.cx).abs() - self.hx + self.r;
        let dy = (y - self.cy).abs() - self.hy + self.r;
        let (ox, oy) = (dx.max(0.0), dy.max(0.0));
        (ox * ox + oy * oy).sqrt() + dx.max(dy).min(0.0) - self.r
    }
}
fn rr_of(r: Rect, radius: i32) -> RR {
    let m = r.w.min(r.h) / 2;
    let radius = radius.min(m).max(0);
    RR {
        cx: r.x as f32 + r.w as f32 / 2.0,
        cy: r.y as f32 + r.h as f32 / 2.0,
        hx: r.w as f32 / 2.0,
        hy: r.h as f32 / 2.0,
        r: radius as f32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mix_ends() {
        assert_eq!(mix(0x000000, 0xFFFFFF, 255), 0xFFFFFF);
        assert_eq!(mix(0x123456, 0xFFFFFF, 0), 0x123456);
        let m = mix(0x000000, 0xFF0000, 128);
        assert!((m >> 16) > 120 && (m >> 16) < 136 && m & 0xFFFF == 0);
    }
    #[test]
    fn fill_clip() {
        let mut px = vec![0u32; 16];
        let mut fb = Fb::new(&mut px, 4, 4);
        fb.set_clip(rect(1, 1, 2, 2));
        fb.fill(rect(0, 0, 4, 4), 0xABCDEF);
        assert_eq!(px.iter().filter(|&&p| p == 0xABCDEF).count(), 4);
    }
}
