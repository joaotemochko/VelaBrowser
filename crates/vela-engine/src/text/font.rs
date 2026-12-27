//! Texto das paginas com fontes TrueType/OpenType (ab_glyph; portado de
//! font.c + varfont.c).
//!
//! Familias embutidas vem das fontes do sistema (sysfonts.rs), escolhidas
//! como o fontconfig faria. Fontes web (@font-face: TTF, OTF, WOFF, WOFF2)
//! entram como familias novas; cada face so e baixada quando algum texto a
//! usa. Enquanto nao chega, o texto sai na familia de reserva e a pagina
//! refaz o layout quando ela chegar. Fontes variaveis: uma instancia por
//! peso (eixo wght). Avancos e glifos ficam em cache por instancia.

use super::sysfonts;
use crate::css::{FAM_BUILTIN, FAM_SANS};
use crate::gfx::{mix, Fb};
use ab_glyph::{point, Font, FontVec, GlyphId, PxScale, VariableFont};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

pub const SYMBOLS: usize = 6;
pub const NBUILTIN: usize = 19;
const MAXFACES: usize = 400;
const MAXFAMS: usize = 256;

pub type FontId = u32;

struct Face {
    font: Option<Rc<FontVec>>,
    /// 0 declarada, 1 pronta, 2 falhou, 3 baixando
    state: u8,
    var: bool,
    wmin: i32,
    wdef: i32,
    wmax: i32,
    /// instancia: face de origem e peso
    base: usize,
    inst_w: i32,
    url: String,
    data: Option<Rc<Vec<u8>>>,
    asc: f32,
    desc: f32,
    gap: f32,
    upem: f32,
    height: f32,
    /// pares de kerning (codigos < 256) em unidades da fonte
    kern: Option<Rc<HashMap<(u8, u8), i16>>>,
}
impl Face {
    fn empty() -> Face {
        Face {
            font: None,
            state: 0,
            var: false,
            wmin: 0,
            wdef: 0,
            wmax: 0,
            base: 0,
            inst_w: 0,
            url: String::new(),
            data: None,
            asc: 0.0,
            desc: 0.0,
            gap: 0.0,
            upem: 1000.0,
            height: 1000.0,
            kern: None,
        }
    }
}

/// Kerning dos pares Latin-1 (como o Chrome, que aplica a feature `kern`
/// por padrao): lookups da GPOS ligadas a `kern`, ou a tabela `kern` antiga.
fn kern_pairs(data: &[u8]) -> Option<Rc<HashMap<(u8, u8), i16>>> {
    use ttf_parser::gpos::{PairAdjustment, PositioningSubtable};
    let face = ttf_parser::Face::parse(data, 0).ok()?;
    let gids: Vec<(u8, ttf_parser::GlyphId)> =
        (32u8..=255).filter_map(|c| face.glyph_index(c as char).filter(|g| g.0 != 0).map(|g| (c, g))).collect();
    let mut out: HashMap<(u8, u8), i16> = HashMap::new();
    if let Some(gpos) = face.tables().gpos {
        let tag = ttf_parser::Tag::from_bytes(b"kern");
        // as lookups da feature kern do script latino (ou DFLT), idioma
        // padrao -- cada script costuma ter a sua copia dos mesmos pares
        let script = gpos
            .scripts
            .find(ttf_parser::Tag::from_bytes(b"latn"))
            .or_else(|| gpos.scripts.find(ttf_parser::Tag::from_bytes(b"DFLT")))
            .or_else(|| gpos.scripts.get(0));
        let mut lookups: Vec<u16> = Vec::new();
        if let Some(ls) = script.and_then(|sc| sc.default_language) {
            for fi in ls.feature_indices {
                let Some(f) = gpos.features.get(fi) else { continue };
                if f.tag == tag {
                    for li in f.lookup_indices {
                        if !lookups.contains(&li) {
                            lookups.push(li);
                        }
                    }
                }
            }
        }
        for li in lookups {
            let Some(lk) = gpos.lookups.get(li) else { continue };
            // dentro de uma lookup vale a primeira subtabela que cobre o par;
            // lookups diferentes se somam
            let mut one: HashMap<(u8, u8), i16> = HashMap::new();
            for st in lk.subtables.into_iter::<PositioningSubtable>() {
                let PositioningSubtable::Pair(pa) = st else { continue };
                match pa {
                    PairAdjustment::Format1 { coverage, sets } => {
                        for &(c1, g1) in &gids {
                            let Some(set) = coverage.get(g1).and_then(|i| sets.get(i)) else { continue };
                            for &(c2, g2) in &gids {
                                if let Some((v, _)) = set.get(g2) {
                                    one.entry((c1, c2)).or_insert(v.x_advance);
                                }
                            }
                        }
                    }
                    PairAdjustment::Format2 { coverage, classes, matrix } => {
                        for &(c1, g1) in &gids {
                            if coverage.get(g1).is_none() {
                                continue;
                            }
                            let k1 = classes.0.get(g1);
                            for &(c2, g2) in &gids {
                                if let Some((v, _)) = matrix.get((k1, classes.1.get(g2))) {
                                    one.entry((c1, c2)).or_insert(v.x_advance);
                                }
                            }
                        }
                    }
                }
            }
            for (k, v) in one {
                if v != 0 {
                    *out.entry(k).or_insert(0) += v;
                }
            }
        }
    } else if let Some(kern) = face.tables().kern {
        for st in kern.subtables {
            if !st.horizontal || st.variable || st.has_cross_stream {
                continue;
            }
            for &(c1, g1) in &gids {
                for &(c2, g2) in &gids {
                    if let Some(v) = st.glyphs_kerning(g1, g2).filter(|v| *v != 0) {
                        out.entry((c1, c2)).or_insert(v);
                    }
                }
            }
        }
    }
    out.retain(|_, v| *v != 0);
    (!out.is_empty()).then(|| Rc::new(out))
}

struct FVar {
    face: usize,
    wlo: i32,
    whi: i32,
    italic: bool,
}
struct Family {
    name: String,
    v: Vec<FVar>,
}

pub struct FontInst {
    fam: u8,
    fb: u8,
    italic: bool,
    fake_bold: bool,
    weight: u16,
    px: i32,
    ver: u32,
    face: usize,
    fbface: usize,
    /// px por unidade da fonte
    scale: f32,
    fbscale: f32,
    sscale: f32,
    asc: i32,
    desc: i32,
    gap: i32,
    /// avanco em 1/64 px (0xFFFF = ainda nao medido)
    adv: [u16; 256],
}

struct Glyph {
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    bmp: Vec<u8>,
}

struct State {
    faces: Vec<Face>,
    fams: Vec<Family>,
    insts: Vec<FontInst>,
    ihash: HashMap<(u8, u8, u16, bool, i32), FontId>,
    glyphs: HashMap<(FontId, u32), Option<Glyph>>,
    ver: u32,
    changed: bool,
    inflight: i32,
    requests: Vec<(usize, String)>,
}

thread_local! {
    static ST: RefCell<State> = RefCell::new(State::new());
}

impl State {
    fn new() -> State {
        let faces = (0..NBUILTIN).map(|_| Face::empty()).collect();
        const B: [(&str, [usize; 4]); 5] = [
            ("sans-serif", [0, 1, 2, 3]),
            ("monospace", [4, 5, 4, 5]),
            ("serif", [7, 8, 9, 10]),
            ("arial", [11, 12, 13, 14]),
            ("times", [15, 16, 17, 18]),
        ];
        let fams = B
            .iter()
            .map(|(n, f)| Family {
                name: n.to_string(),
                v: (0..4)
                    .map(|k| FVar {
                        face: f[k],
                        wlo: if k & 1 != 0 { 700 } else { 400 },
                        whi: if k & 1 != 0 { 700 } else { 400 },
                        italic: k >> 1 != 0,
                    })
                    .collect(),
            })
            .collect();
        State {
            faces,
            fams,
            insts: Vec::new(),
            ihash: HashMap::new(),
            glyphs: HashMap::new(),
            ver: 1,
            changed: false,
            inflight: 0,
            requests: Vec::new(),
        }
    }

    fn set_face_font(f: &mut Face, font: FontVec) {
        f.upem = font.units_per_em().unwrap_or(1000.0).max(1.0);
        f.asc = font.ascent_unscaled();
        f.desc = -font.descent_unscaled();
        f.gap = font.line_gap_unscaled().max(0.0);
        f.height = font.height_unscaled().max(1.0);
        f.font = Some(Rc::new(font));
        f.state = 1;
    }

    fn face_ok(&mut self, i: usize) -> bool {
        if i < NBUILTIN && self.faces[i].state == 0 {
            let data = sysfonts::load(i);
            match data.as_ref().and_then(|d| FontVec::try_from_vec(d.to_vec()).ok()) {
                Some(font) => {
                    Self::set_face_font(&mut self.faces[i], font);
                    self.faces[i].kern = data.as_deref().and_then(kern_pairs);
                }
                None => self.faces[i].state = 2,
            }
        }
        self.faces[i].state == 1
    }

    fn family_id(&self, name: &str) -> i32 {
        self.fams.iter().skip(FAM_BUILTIN as usize).position(|f| f.name == name).map(|p| (p + FAM_BUILTIN as usize) as i32).unwrap_or(-1)
    }

    fn face_request(&mut self, i: usize) {
        if self.faces[i].state != 0 {
            return;
        }
        self.faces[i].state = 3;
        self.inflight += 1;
        let url = self.faces[i].url.clone();
        if crate::util::istarts(&url, "data:") {
            let data = crate::util::data_url(&url).and_then(|(_, b)| super::woff::decode(&b));
            self.face_ready(i, data);
            return;
        }
        self.requests.push((i, url));
    }

    fn face_ready(&mut self, i: usize, data: Option<Vec<u8>>) {
        self.inflight -= 1;
        let f = &mut self.faces[i];
        let font = data.as_ref().and_then(|d| FontVec::try_from_vec(d.clone()).ok());
        match font {
            Some(mut font) => {
                if f.base == 0 {
                    if let Some(ax) = font.variations().into_iter().find(|a| &a.tag == b"wght") {
                        if ax.max_value > ax.min_value {
                            f.var = true;
                            f.wmin = ax.min_value as i32;
                            f.wdef = ax.default_value as i32;
                            f.wmax = ax.max_value as i32;
                        }
                    }
                } else {
                    font.set_variation(b"wght", f.inst_w as f32);
                }
                f.kern = if f.base == 0 { data.as_deref().and_then(kern_pairs) } else { None };
                f.data = data.map(Rc::new);
                Self::set_face_font(f, font);
                self.ver += 1;
                self.changed = true;
                self.glyphs.clear(); // glifos guardados podem ser da reserva
            }
            None => f.state = 2,
        }
    }

    /// Instancia de uma fonte variavel num peso.
    fn face_instance(&mut self, base: usize, w: i32) -> Option<usize> {
        if let Some(i) = (NBUILTIN..self.faces.len()).find(|&i| self.faces[i].base == base && self.faces[i].inst_w == w) {
            return Some(i);
        }
        if self.faces.len() >= MAXFACES {
            return None;
        }
        let i = self.faces.len();
        let mut f = Face::empty();
        f.base = base;
        f.inst_w = w;
        f.state = 3;
        self.faces.push(f);
        self.inflight += 1;
        let data = self.faces[base].data.as_ref().map(|d| d.to_vec());
        self.face_ready(i, data);
        self.faces[i].kern = self.faces[base].kern.clone();
        Some(i)
    }

    /// A variante mais proxima (regras do CSS Fonts, simplificadas).
    /// Devolve (face, pronta, peso que a face realmente tem).
    fn pick(&mut self, fam: usize, want: i32, italic: bool) -> (Option<usize>, bool, i32) {
        let f = &self.fams[fam];
        let (mut best, mut bs, mut bw) = (None, i32::MAX, 400);
        for v in &f.v {
            let (lo, hi) = (v.wlo, v.whi);
            let mut s = if v.italic != italic { 100_000 } else { 0 };
            let w;
            if want >= lo && want <= hi {
                w = want;
            } else if want > 500 {
                w = if hi < want { hi } else { lo };
                s += if hi < want { 1000 + want - hi } else { lo - want };
            } else if want < 400 {
                w = if lo > want { lo } else { hi };
                s += if lo > want { 1000 + lo - want } else { want - hi };
            } else if lo > want && lo <= 500 {
                w = lo;
                s += lo - want;
            } else if hi < want {
                w = hi;
                s += 600 + want - hi;
            } else {
                w = lo;
                s += 2000 + lo - want;
            }
            if s < bs {
                bs = s;
                best = Some(v.face);
                bw = w;
            }
        }
        let best = match best {
            Some(b) => b,
            None => return (None, false, bw),
        };
        if best < NBUILTIN {
            self.face_ok(best);
        } else if self.faces[best].state == 0 {
            self.face_request(best);
        }
        let ready = self.faces[best].state == 1;
        if ready && self.faces[best].var {
            let fb = &self.faces[best];
            let w = ((bw.clamp(fb.wmin, fb.wmax) + 50) / 100) * 100;
            if w != fb.wdef {
                if let Some(inst) = self.face_instance(best, w) {
                    if self.faces[inst].state == 2 {
                        return (Some(best), true, bw);
                    }
                    return (Some(inst), self.faces[inst].state == 1, bw);
                }
            }
        }
        (Some(best), ready, bw)
    }

    fn inst_init(&mut self, id: FontId) {
        let (fam, fbf, weight, italic, px) = {
            let f = &self.insts[id as usize];
            (f.fam, f.fb, f.weight as i32, f.italic, f.px)
        };
        let (fbface, _, fgot) = self.pick(if fbf < FAM_BUILTIN { fbf as usize } else { FAM_SANS as usize }, weight, italic);
        let fbface = fbface.unwrap_or(0);
        let (mut face, rd, mut got) =
            if (fam as usize) < self.fams.len() { self.pick(fam as usize, weight, italic) } else { (None, false, 400) };
        if face.is_none() || !rd {
            face = Some(fbface);
            got = fgot;
        }
        let face = face.unwrap();
        // garante que a face principal e a reserva estao prontas (embutidas)
        if !self.face_ok_any(face) {
            self.face_ok(0);
        }
        let face = if self.faces[face].state == 1 { face } else { 0 };
        let fbface = if self.faces[fbface].state == 1 { fbface } else { 0 };
        let sym = self.face_ok(SYMBOLS);
        let p = &self.faces[face];
        let scale = px as f32 / p.upem;
        let fbscale = px as f32 / self.faces[fbface].upem;
        let sscale = if sym { px as f32 / self.faces[SYMBOLS].upem } else { 0.0 };
        let (asc, desc, gap) = ((p.asc * scale + 0.5) as i32, (p.desc * scale + 0.5) as i32, (p.gap * scale + 0.5) as i32);
        let ver = self.ver;
        let f = &mut self.insts[id as usize];
        f.face = face;
        f.fbface = fbface;
        f.fake_bold = weight >= 600 && got < 600;
        f.scale = scale;
        f.fbscale = fbscale;
        f.sscale = sscale;
        f.asc = asc;
        f.desc = desc;
        f.gap = gap;
        f.adv = [0xFFFF; 256];
        f.ver = ver;
    }
    fn face_ok_any(&mut self, i: usize) -> bool {
        if i < NBUILTIN {
            self.face_ok(i)
        } else {
            self.faces[i].state == 1
        }
    }

    fn get(&mut self, fam: u8, fb: u8, weight: i32, italic: bool, px: i32) -> FontId {
        let px = px.clamp(6, 400);
        let weight = if weight < 100 { 400 } else { weight.min(1000) } as u16;
        let key = (fam, fb, weight, italic, px);
        if let Some(&id) = self.ihash.get(&key) {
            if self.insts[id as usize].ver != self.ver {
                self.inst_init(id);
            }
            return id;
        }
        if self.insts.len() >= 8192 {
            return self.get(FAM_SANS, FAM_SANS, 400, false, 16);
        }
        let id = self.insts.len() as FontId;
        self.insts.push(FontInst {
            fam,
            fb,
            italic,
            fake_bold: false,
            weight,
            px,
            ver: 0,
            face: 0,
            fbface: 0,
            scale: 1.0,
            fbscale: 1.0,
            sscale: 0.0,
            asc: 0,
            desc: 0,
            gap: 0,
            adv: [0xFFFF; 256],
        });
        self.ihash.insert(key, id);
        self.inst_init(id);
        id
    }

    fn check(&mut self, id: FontId) {
        if self.insts[id as usize].ver != self.ver {
            self.inst_init(id);
        }
    }

    /// A face que tem o glifo: a principal, a reserva ou a de simbolos.
    fn face_for(&self, f: &FontInst, cp: u32) -> (usize, f32, GlyphId) {
        let ch = char::from_u32(cp).unwrap_or('\u{FFFD}');
        let pf = &self.faces[f.face];
        if let Some(font) = &pf.font {
            let g = font.glyph_id(ch);
            if g.0 != 0 {
                return (f.face, f.scale, g);
            }
        }
        if f.fbface != f.face {
            if let Some(font) = &self.faces[f.fbface].font {
                let g = font.glyph_id(ch);
                if g.0 != 0 {
                    return (f.fbface, f.fbscale, g);
                }
            }
        }
        if self.faces[SYMBOLS].state == 1 {
            if let Some(font) = &self.faces[SYMBOLS].font {
                let g = font.glyph_id(ch);
                if g.0 != 0 {
                    return (SYMBOLS, f.sscale, g);
                }
            }
        }
        (f.face, f.scale, GlyphId(0))
    }

    fn adv64(&mut self, id: FontId, cp: u32) -> i32 {
        let cp = if cp == 0xA0 { b' ' as u32 } else { cp };
        if zero_width(cp) {
            return 0;
        }
        let f = &self.insts[id as usize];
        if cp < 256 && f.adv[cp as usize] != 0xFFFF {
            return f.adv[cp as usize] as i32;
        }
        let (fc, sc, g) = self.face_for(f, cp);
        let aw = self.faces[fc].font.as_ref().map(|font| font.h_advance_unscaled(g)).unwrap_or(0.0);
        let v = (aw * sc * 64.0 + 0.5) as i32;
        if cp < 256 {
            self.insts[id as usize].adv[cp as usize] = v.clamp(0, 0xFFFE) as u16;
        }
        v
    }

    /// ajuste de kerning entre `a` e `b` (1/64 px); so na mesma face
    fn kern64(&self, id: FontId, a: u32, b: u32) -> i32 {
        if a >= 256 || b >= 256 || a < 32 || b < 32 {
            return 0;
        }
        let f = &self.insts[id as usize];
        let Some(k) = &self.faces[f.face].kern else { return 0 };
        let Some(&v) = k.get(&(a as u8, b as u8)) else { return 0 };
        // os dois glifos tem que vir da face principal (nao da reserva)
        let has = |cp: u32| self.faces[f.face].font.as_ref().is_some_and(|font| font.glyph_id(char::from_u32(cp).unwrap_or(' ')).0 != 0);
        if !has(a) || !has(b) {
            return 0;
        }
        (v as f32 * f.scale * 64.0).round() as i32
    }

    fn glyph(&mut self, id: FontId, cp: u32) -> bool {
        if self.glyphs.contains_key(&(id, cp)) {
            return true;
        }
        if self.glyphs.len() > 12000 {
            self.glyphs.clear();
        }
        let f = &self.insts[id as usize];
        let (fc, sc, g) = self.face_for(f, cp);
        let face = &self.faces[fc];
        let r = face.font.as_ref().and_then(|font| {
            // ab_glyph mede a escala pela altura (ascent - descent)
            let scale = PxScale::from(sc * face.height);
            let gl = g.with_scale_and_position(scale, point(0.0, 0.0));
            let og = font.outline_glyph(gl)?;
            let b = og.px_bounds();
            let (x0, y0) = (b.min.x.floor() as i32, b.min.y.floor() as i32);
            let w = (b.max.x.ceil() as i32 - x0).max(0);
            let h = (b.max.y.ceil() as i32 - y0).max(0);
            if w == 0 || h == 0 || w > 2000 || h > 2000 {
                return None;
            }
            let mut bmp = vec![0u8; (w * h) as usize];
            og.draw(|x, y, c| {
                let (x, y) = (x as i32, y as i32);
                if x < w && y < h {
                    bmp[(y * w + x) as usize] = (c * 255.0 + 0.5).min(255.0) as u8;
                }
            });
            Some(Glyph { x0, y0, w, h, bmp })
        });
        self.glyphs.insert((id, cp), r);
        true
    }
}

fn zero_width(cp: u32) -> bool {
    cp == 0xAD || (0x200B..=0x200F).contains(&cp) || cp == 0xFEFF || cp == 0x2060
}

// ------------------------------------------------------------------- API

/// Nome (minusculo, sem aspas) -> familia web; -1 se nao ha.
pub fn family_id(name: &str) -> i32 {
    ST.with(|s| s.borrow().family_id(name))
}

/// @font-face: registra a face (baixada so quando for usada).
pub fn face_add(family: &str, url: &str, wlo: i32, whi: i32, italic: bool) {
    if family.is_empty() || url.is_empty() {
        return;
    }
    ST.with(|s| {
        let mut s = s.borrow_mut();
        let mut fi = s.family_id(family);
        if fi < 0 {
            if s.fams.len() >= MAXFAMS {
                return;
            }
            fi = s.fams.len() as i32;
            s.fams.push(Family { name: family.to_string(), v: Vec::new() });
        }
        let whi = whi.max(wlo);
        let fm = &s.fams[fi as usize];
        if fm.v.iter().any(|v| v.wlo == wlo && v.whi == whi && v.italic == italic) || fm.v.len() >= 24 {
            return; // a primeira declaracao vale
        }
        let face = match (NBUILTIN..s.faces.len()).find(|&i| s.faces[i].url == url && s.faces[i].base == 0) {
            Some(f) => f,
            None => {
                if s.faces.len() >= MAXFACES {
                    return;
                }
                let mut f = Face::empty();
                f.url = url.to_string();
                s.faces.push(f);
                s.faces.len() - 1
            }
        };
        s.fams[fi as usize].v.push(FVar { face, wlo, whi, italic });
    });
}

/// Fontes web a baixar (url, face): a aplicacao busca e chama `deliver`.
pub fn take_requests() -> Vec<(usize, String)> {
    ST.with(|s| std::mem::take(&mut s.borrow_mut().requests))
}
/// Entrega uma fonte baixada (ja decodificada com woff::decode) ou a falha.
pub fn deliver(face: usize, sfnt: Option<Vec<u8>>) {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        if face < s.faces.len() && s.faces[face].state == 3 {
            s.face_ready(face, sfnt);
        }
    });
}
/// Alguma fonte web chegou desde a ultima chamada? (refazer o layout)
pub fn pump() -> bool {
    ST.with(|s| std::mem::replace(&mut s.borrow_mut().changed, false))
}
pub fn pending() -> bool {
    ST.with(|s| s.borrow().inflight > 0)
}

pub fn get(fam: u8, fb: u8, weight: i32, italic: bool, px: i32) -> FontId {
    ST.with(|s| s.borrow_mut().get(fam, fb, weight, italic, px))
}

pub fn ascent(f: FontId) -> i32 {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        s.check(f);
        s.insts[f as usize].asc
    })
}
pub fn descent(f: FontId) -> i32 {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        s.check(f);
        s.insts[f as usize].desc
    })
}
pub fn line_gap(f: FontId) -> i32 {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        s.check(f);
        s.insts[f as usize].gap
    })
}
pub fn px(f: FontId) -> i32 {
    ST.with(|s| s.borrow().insts[f as usize].px)
}

/// Largura de `s` em px.
pub fn width(f: FontId, s: &str) -> i32 {
    (width64(f, s) + 32) >> 6
}
/// Largura de `s` em px com letter-spacing (1/64 px, depois de cada caractere, como o Chrome).
pub fn width_ls(f: FontId, s: &str, ls64: i32) -> i32 {
    if ls64 == 0 {
        return width(f, s);
    }
    (width64_ls(f, s, ls64) + 32) >> 6
}
/// Largura em 1/64 px (sem arredondar), com letter-spacing.
pub fn width64_ls(f: FontId, s: &str, ls64: i32) -> i32 {
    let w = width64(f, s);
    if ls64 == 0 {
        w
    } else {
        w + ls64 * s.chars().count() as i32
    }
}
fn width64(f: FontId, s: &str) -> i32 {
    ST.with(|st| {
        let mut st = st.borrow_mut();
        st.check(f);
        let mut w = 0;
        let mut prev = 0u32;
        for ch in s.chars() {
            let cp = ch as u32;
            w += st.adv64(f, cp) + st.kern64(f, prev, cp);
            prev = cp;
        }
        w
    })
}

/// Desenha `s` com a linha de base em `baseline`; ls: letter-spacing em 1/64 px.
#[allow(clippy::too_many_arguments)]
pub fn draw(fb: &mut Fb, f: FontId, x: i32, baseline: i32, s: &str, color: u32, ls: i32) {
    let ca = color >> 24;
    if ca == 0 {
        return;
    }
    let rgb = color & 0xFFFFFF;
    ST.with(|st| {
        let mut st = st.borrow_mut();
        st.check(f);
        let (asc, desc, fake_bold) = {
            let fi = &st.insts[f as usize];
            (fi.asc, fi.desc, fi.fake_bold as i32)
        };
        let cl = fb.clip;
        if baseline - asc - 4 >= cl.y + cl.h || baseline + desc + 4 < cl.y {
            return;
        }
        let mut pen = x * 64;
        let mut prev = 0u32;
        for ch in s.chars() {
            let cp = if ch == '\u{A0}' { b' ' as u32 } else { ch as u32 };
            pen += st.kern64(f, prev, cp);
            prev = cp;
            let a = st.adv64(f, cp);
            if cp != b' ' as u32 && cp != b'\t' as u32 && !zero_width(cp) {
                let gx0 = (pen + 32) >> 6;
                if gx0 > cl.x + cl.w {
                    break;
                }
                st.glyph(f, cp);
                if let Some(Some(g)) = st.glyphs.get(&(f, cp)) {
                    let gx = gx0 + g.x0;
                    let gy = baseline + g.y0;
                    for r in 0..g.h {
                        let py = gy + r;
                        if py < cl.y || py >= cl.y + cl.h {
                            continue;
                        }
                        let src = &g.bmp[(r * g.w) as usize..((r + 1) * g.w) as usize];
                        for k in 0..g.w + fake_bold {
                            let mut al = if k < g.w { src[k as usize] as u32 } else { 0 };
                            if fake_bold != 0 && k > 0 && src[k as usize - 1] as u32 > al {
                                al = src[k as usize - 1] as u32; // negrito sintetico: o glifo engordado 1px
                            }
                            if al == 0 {
                                continue;
                            }
                            let px = gx + k;
                            if px < cl.x || px >= cl.x + cl.w {
                                continue;
                            }
                            if ca < 255 {
                                al = al * ca / 255;
                            }
                            let i = fb.idx(px, py);
                            fb.px[i] = mix(fb.px[i], rgb, al);
                        }
                    }
                }
            }
            pen += a + ls;
        }
    });
}

pub fn reset_cache() {
    ST.with(|s| s.borrow_mut().glyphs.clear());
}

// ------------------------------------------------------------ texto da UI
#[derive(Clone, Copy)]
pub struct UiFont {
    pub px: i32,
    pub weight: i32,
}
pub const FONT_UI: UiFont = UiFont { px: 15, weight: 400 };
pub const FONT_SMALL: UiFont = UiFont { px: 12, weight: 400 };
pub const FONT_TITLE: UiFont = UiFont { px: 26, weight: 600 };

fn ui_font(f: &UiFont) -> FontId {
    get(FAM_SANS, FAM_SANS, f.weight, false, f.px)
}
pub fn text_width(f: &UiFont, s: &str) -> i32 {
    width(ui_font(f), s)
}
/// `y` e o topo da linha; centraliza a altura do texto numa linha de 1.25 em.
pub fn text_draw(fb: &mut Fb, f: &UiFont, x: i32, y: i32, s: &str, rgb: u32) {
    let fi = ui_font(f);
    let lh = f.px * 5 / 4;
    let (a, d) = (ascent(fi), descent(fi));
    draw(fb, fi, x, y + (lh - (a + d)) / 2 + a, s, 0xFF00_0000 | rgb, 0);
}
pub fn text_center(fb: &mut Fb, f: &UiFont, r: crate::gfx::Rect, s: &str, rgb: u32) {
    let fi = ui_font(f);
    let w = width(fi, s);
    let (a, d) = (ascent(fi), descent(fi));
    draw(fb, fi, r.x + (r.w - w) / 2, r.y + (r.h - (a + d)) / 2 + a, s, 0xFF00_0000 | rgb, 0);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn system_font_measures_and_draws() {
        if sysfonts::load(0).is_none() {
            return; // sem fontes no sistema (CI minimo)
        }
        let f = get(FAM_SANS, FAM_SANS, 400, false, 16);
        let w1 = width(f, "i");
        let w2 = width(f, "WWWW");
        assert!(w1 > 0 && w2 > w1 * 4);
        assert!(ascent(f) > 8 && ascent(f) < 24);
        let mut px = vec![0xFFFFFFu32; 100 * 30];
        let mut fb = Fb::new(&mut px, 100, 30);
        draw(&mut fb, f, 2, 20, "Olá", 0xFF000000, 0);
        assert!(px.iter().any(|&p| p != 0xFFFFFF));
        let b = get(FAM_SANS, FAM_SANS, 700, false, 16);
        assert!(width(b, "WWWW") >= w2);
    }
}
