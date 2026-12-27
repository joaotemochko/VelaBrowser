//! Fontes web comprimidas -> TrueType/OpenType comum (sfnt).
//!
//!   WOFF 1: cada tabela comprimida com zlib.
//!   WOFF 2: todas as tabelas num bloco Brotli; glyf/loca (e as vezes hmtx)
//!           vem "transformadas" e sao reconstruidas aqui (W3C WOFF2, sec. 5).
//!
//! Funcao pura: roda em qualquer thread.

use std::io::Read;

fn rd32(p: &[u8]) -> u32 {
    u32::from_be_bytes([p[0], p[1], p[2], p[3]])
}
fn rd16(p: &[u8]) -> u16 {
    u16::from_be_bytes([p[0], p[1]])
}
fn wr16(o: &mut Vec<u8>, v: u32) {
    o.extend_from_slice(&(v as u16).to_be_bytes());
}
fn tag(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}

struct Tab {
    tag: u32,
    data: Vec<u8>,
}

/// Monta o arquivo sfnt a partir das tabelas.
fn build_sfnt(flavor: u32, t: &[Tab]) -> Vec<u8> {
    let n = t.len();
    let mut size = 12 + 16 * n;
    for x in t {
        size += (x.data.len() + 3) & !3;
    }
    let mut o = vec![0u8; size];
    let mut es = 0;
    while (2 << es) <= n {
        es += 1;
    }
    o[0..4].copy_from_slice(&flavor.to_be_bytes());
    o[4..6].copy_from_slice(&(n as u16).to_be_bytes());
    o[6..8].copy_from_slice(&((16u32 << es) as u16).to_be_bytes());
    o[8..10].copy_from_slice(&(es as u16).to_be_bytes());
    o[10..12].copy_from_slice(&((n as u32 * 16).wrapping_sub(16 << es) as u16).to_be_bytes());
    let mut off = 12 + 16 * n;
    for (i, x) in t.iter().enumerate() {
        let d = 12 + 16 * i;
        o[d..d + 4].copy_from_slice(&x.tag.to_be_bytes());
        o[d + 8..d + 12].copy_from_slice(&(off as u32).to_be_bytes());
        o[d + 12..d + 16].copy_from_slice(&(x.data.len() as u32).to_be_bytes());
        o[off..off + x.data.len()].copy_from_slice(&x.data);
        off += (x.data.len() + 3) & !3;
    }
    o
}

fn woff1(d: &[u8]) -> Option<Vec<u8>> {
    if d.len() < 44 {
        return None;
    }
    let flavor = rd32(&d[4..]);
    let nt = rd16(&d[12..]) as usize;
    if nt == 0 || nt > 64 || 44 + 20 * nt > d.len() {
        return None;
    }
    let mut t = Vec::with_capacity(nt);
    for i in 0..nt {
        let e = &d[44 + 20 * i..];
        let (off, clen, olen) = (rd32(&e[4..]) as usize, rd32(&e[8..]) as usize, rd32(&e[12..]) as usize);
        if off + clen > d.len() || olen > 32 << 20 {
            return None;
        }
        let data = if clen < olen {
            let mut out = Vec::with_capacity(olen);
            flate2::read::ZlibDecoder::new(&d[off..off + clen]).take(olen as u64 + 1).read_to_end(&mut out).ok()?;
            if out.len() != olen {
                return None;
            }
            out
        } else {
            d[off..off + olen.min(clen)].to_vec()
        };
        t.push(Tab { tag: rd32(e), data });
    }
    Some(build_sfnt(flavor, &t))
}

const KNOWN: [&[u8; 4]; 63] = [
    b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"OS/2", b"post", b"cvt ", b"fpgm", b"glyf", b"loca", b"prep", b"CFF ", b"VORG",
    b"EBDT", b"EBLC", b"gasp", b"hdmx", b"kern", b"LTSH", b"PCLT", b"VDMX", b"vhea", b"vmtx", b"BASE", b"GDEF", b"GPOS", b"GSUB", b"EBSC",
    b"JSTF", b"MATH", b"CBDT", b"CBLC", b"COLR", b"CPAL", b"SVG ", b"sbix", b"acnt", b"avar", b"bdat", b"bloc", b"bsln", b"cvar", b"fdsc",
    b"feat", b"fmtx", b"fvar", b"gvar", b"hsty", b"just", b"lcar", b"mort", b"morx", b"opbd", b"prop", b"trak", b"Zapf", b"Silf", b"Glat",
    b"Gloc", b"Feat", b"Sill",
];

struct Rd<'a> {
    p: &'a [u8],
    i: usize,
    bad: bool,
}
impl<'a> Rd<'a> {
    fn new(p: &'a [u8]) -> Self {
        Rd { p, i: 0, bad: false }
    }
    fn r8(&mut self) -> u32 {
        if self.i + 1 > self.p.len() {
            self.bad = true;
            return 0;
        }
        self.i += 1;
        self.p[self.i - 1] as u32
    }
    fn r16(&mut self) -> u32 {
        if self.i + 2 > self.p.len() {
            self.bad = true;
            return 0;
        }
        self.i += 2;
        rd16(&self.p[self.i - 2..]) as u32
    }
    fn r32(&mut self) -> u32 {
        if self.i + 4 > self.p.len() {
            self.bad = true;
            return 0;
        }
        self.i += 4;
        rd32(&self.p[self.i - 4..])
    }
    fn b128(&mut self) -> u32 {
        let mut v: u32 = 0;
        for k in 0..5 {
            let b = self.r8();
            if k == 0 && b == 0x80 {
                self.bad = true;
                return 0;
            }
            if v & 0xFE00_0000 != 0 {
                self.bad = true;
                return 0;
            }
            v = (v << 7) | (b & 0x7F);
            if b & 0x80 == 0 {
                return v;
            }
        }
        self.bad = true;
        0
    }
    fn r255(&mut self) -> u32 {
        let c = self.r8();
        match c {
            253 => self.r16(),
            255 => self.r8() + 253,
            254 => self.r8() + 506,
            _ => c,
        }
    }
}

fn pad4(o: &mut Vec<u8>) {
    while o.len() & 3 != 0 {
        o.push(0);
    }
}
fn with_sign(flag: i32, v: i32) -> i32 {
    if flag & 1 != 0 {
        v
    } else {
        -v
    }
}

struct Glyf {
    glyf: Vec<u8>,
    loca: Vec<u8>,
    index_fmt: u32,
    xmin: Vec<i16>,
}

/// glyf/loca transformados -> glyf/loca normais.
fn rebuild_glyf(src: &[u8]) -> Option<Glyf> {
    let mut h = Rd::new(src);
    h.r16();
    let opt = h.r16();
    let ng = h.r16() as usize;
    let ifmt = h.r16();
    let mut sz = [0usize; 7];
    for s in sz.iter_mut() {
        *s = h.r32() as usize;
    }
    if h.bad {
        return None;
    }
    let mut off = h.i;
    let mut st: Vec<Rd> = Vec::with_capacity(7);
    for s in sz {
        if off + s > src.len() {
            return None;
        }
        st.push(Rd::new(&src[off..off + s]));
        off += s;
    }
    let overlap = if opt & 1 != 0 {
        if off + ng.div_ceil(8) > src.len() {
            return None;
        }
        Some(&src[off..])
    } else {
        None
    };
    let [mut nc, mut np, mut fl, mut gl, mut co, mut bb, mut ins]: [Rd; 7] = st.try_into().ok()?;
    let bbmap = ng.div_ceil(32) * 4;
    if bb.p.len() < bbmap {
        return None;
    }
    let bbits = bb.p;
    bb.i = bbmap;
    let mut xmin = vec![0i16; ng.max(1)];
    let mut offs = vec![0u32; ng + 1];
    let mut glyf: Vec<u8> = Vec::with_capacity(src.len() * 2);
    let mut xs: Vec<i32> = Vec::new();
    let mut ys: Vec<i32> = Vec::new();
    let mut on: Vec<bool> = Vec::new();
    let mut ends: Vec<u16> = Vec::new();
    for g in 0..ng {
        offs[g] = glyf.len() as u32;
        let ncont = nc.r16() as u16 as i16 as i32;
        let has_bb = (bbits[g >> 3] >> (7 - (g & 7))) & 1 != 0;
        if ncont == 0 {
            if has_bb {
                return None;
            }
            continue;
        }
        if ncont < 0 {
            // composto: os componentes sao copiados como estao
            let c0 = co.i;
            let mut have_instr = false;
            loop {
                let f = co.r16();
                co.r16();
                co.i += if f & 1 != 0 { 4 } else { 2 };
                if f & 8 != 0 {
                    co.i += 2;
                } else if f & 0x40 != 0 {
                    co.i += 4;
                } else if f & 0x80 != 0 {
                    co.i += 8;
                }
                if f & 0x100 != 0 {
                    have_instr = true;
                }
                if co.i > co.p.len() {
                    return None;
                }
                if f & 0x20 == 0 {
                    break;
                }
            }
            if !has_bb {
                return None;
            }
            wr16(&mut glyf, 0xFFFF);
            for k in 0..4 {
                let v = bb.r16();
                if k == 0 {
                    xmin[g] = v as u16 as i16;
                }
                wr16(&mut glyf, v);
            }
            glyf.extend_from_slice(&co.p[c0..co.i]);
            if have_instr {
                let il = gl.r255() as usize;
                if ins.i + il > ins.p.len() {
                    return None;
                }
                wr16(&mut glyf, il as u32);
                glyf.extend_from_slice(&ins.p[ins.i..ins.i + il]);
                ins.i += il;
            }
            pad4(&mut glyf);
            continue;
        }
        // simples
        ends.clear();
        let mut npts: usize = 0;
        for _ in 0..ncont {
            npts += np.r255() as usize;
            ends.push((npts as u32).wrapping_sub(1) as u16);
        }
        if np.bad || npts > 65535 {
            return None;
        }
        xs.resize(npts, 0);
        ys.resize(npts, 0);
        on.resize(npts, false);
        let (mut x, mut y) = (0i32, 0i32);
        let (mut bx0, mut by0, mut bx1, mut by1) = (0, 0, 0, 0);
        for i in 0..npts {
            let flag0 = fl.r8() as i32;
            on[i] = flag0 >> 7 == 0;
            let flag = flag0 & 0x7F;
            let nb = if flag < 84 {
                1
            } else if flag < 120 {
                2
            } else if flag < 124 {
                3
            } else {
                4
            };
            if gl.i + nb > gl.p.len() {
                return None;
            }
            let t = &gl.p[gl.i..];
            let (t0, t1, t2, t3) =
                (t[0] as i32, *t.get(1).unwrap_or(&0) as i32, *t.get(2).unwrap_or(&0) as i32, *t.get(3).unwrap_or(&0) as i32);
            let (dx, dy) = if flag < 10 {
                (0, with_sign(flag, ((flag & 14) << 7) + t0))
            } else if flag < 20 {
                (with_sign(flag, (((flag - 10) & 14) << 7) + t0), 0)
            } else if flag < 84 {
                let b0 = flag - 20;
                (with_sign(flag, 1 + (b0 & 0x30) + (t0 >> 4)), with_sign(flag >> 1, 1 + ((b0 & 0x0C) << 2) + (t0 & 0x0F)))
            } else if flag < 120 {
                let b0 = flag - 84;
                (with_sign(flag, 1 + ((b0 / 12) << 8) + t0), with_sign(flag >> 1, 1 + (((b0 % 12) >> 2) << 8) + t1))
            } else if flag < 124 {
                (with_sign(flag, (t0 << 4) + (t1 >> 4)), with_sign(flag >> 1, ((t1 & 0x0F) << 8) + t2))
            } else {
                (with_sign(flag, (t0 << 8) + t1), with_sign(flag >> 1, (t2 << 8) + t3))
            };
            gl.i += nb;
            x += dx;
            y += dy;
            xs[i] = x;
            ys[i] = y;
            if i == 0 || x < bx0 {
                bx0 = x;
            }
            if i == 0 || x > bx1 {
                bx1 = x;
            }
            if i == 0 || y < by0 {
                by0 = y;
            }
            if i == 0 || y > by1 {
                by1 = y;
            }
        }
        if fl.bad {
            return None;
        }
        let il = gl.r255() as usize;
        if gl.bad || ins.i + il > ins.p.len() {
            return None;
        }
        wr16(&mut glyf, ncont as u32);
        if has_bb {
            for k in 0..4 {
                let v = bb.r16();
                if k == 0 {
                    xmin[g] = v as u16 as i16;
                }
                wr16(&mut glyf, v);
            }
        } else {
            xmin[g] = bx0 as i16;
            for v in [bx0, by0, bx1, by1] {
                wr16(&mut glyf, v as u32);
            }
        }
        for &e in &ends {
            wr16(&mut glyf, e as u32);
        }
        wr16(&mut glyf, il as u32);
        glyf.extend_from_slice(&ins.p[ins.i..ins.i + il]);
        ins.i += il;
        // flags sem compressao; coordenadas sempre em 16 bits
        for i in 0..npts {
            let mut f: u8 = on[i] as u8;
            if i == 0 {
                if let Some(ov) = overlap {
                    if (ov[g >> 3] >> (7 - (g & 7))) & 1 != 0 {
                        f |= 0x40;
                    }
                }
            }
            glyf.push(f);
        }
        let mut p = 0;
        for &v in &xs[..npts] {
            wr16(&mut glyf, (v - p) as u32);
            p = v;
        }
        p = 0;
        for &v in &ys[..npts] {
            wr16(&mut glyf, (v - p) as u32);
            p = v;
        }
        pad4(&mut glyf);
        if glyf.len() > 128 << 20 {
            return None;
        }
    }
    offs[ng] = glyf.len() as u32;
    let mut loca = Vec::with_capacity((ng + 1) * 4);
    for &o in &offs {
        if ifmt != 0 {
            loca.extend_from_slice(&o.to_be_bytes());
        } else {
            wr16(&mut loca, o / 2);
        }
    }
    xmin.truncate(ng);
    Some(Glyf { glyf, loca, index_fmt: ifmt, xmin })
}

/// hmtx transformado -> tabela comum (lsb = xMin do glifo quando omitido).
fn rebuild_hmtx(src: &[u8], nhm: usize, ng: usize, xmin: &[i16]) -> Option<Vec<u8>> {
    let mut r = Rd::new(src);
    let flags = r.r8();
    if nhm < 1 || nhm > ng || xmin.len() < ng {
        return None;
    }
    let adv: Vec<u16> = (0..nhm).map(|_| r.r16() as u16).collect();
    let mut lsb = vec![0i16; ng];
    for (i, l) in lsb.iter_mut().enumerate().take(nhm) {
        *l = if flags & 1 != 0 { xmin[i] } else { r.r16() as u16 as i16 };
    }
    for (i, l) in lsb.iter_mut().enumerate().skip(nhm) {
        *l = if flags & 2 != 0 { xmin[i] } else { r.r16() as u16 as i16 };
    }
    if r.bad {
        return None;
    }
    let mut o = Vec::with_capacity(4 * nhm + 2 * (ng - nhm));
    for i in 0..nhm {
        wr16(&mut o, adv[i] as u32);
        wr16(&mut o, lsb[i] as u16 as u32);
    }
    for l in &lsb[nhm..] {
        wr16(&mut o, *l as u16 as u32);
    }
    Some(o)
}

fn woff2(d: &[u8]) -> Option<Vec<u8>> {
    if d.len() < 48 {
        return None;
    }
    let flavor = rd32(&d[4..]);
    let nt = rd16(&d[12..]) as usize;
    let comp = rd32(&d[20..]) as usize;
    if flavor == tag(b"ttcf") || nt == 0 || nt > 64 {
        return None;
    }
    let mut r = Rd::new(d);
    r.i = 48;
    struct E {
        tag: u32,
        tlen: usize,
        xf: bool,
    }
    let mut e: Vec<E> = Vec::with_capacity(nt);
    let mut total = 0usize;
    for _ in 0..nt {
        let fl = r.r8();
        let t = if fl & 63 == 63 { r.r32() } else { tag(KNOWN[(fl & 63) as usize]) };
        let ver = fl >> 6;
        let olen = r.b128() as usize;
        let is_gl = t == tag(b"glyf") || t == tag(b"loca");
        let xf = if is_gl { ver == 0 } else { ver != 0 };
        let tlen = if xf { r.b128() as usize } else { olen };
        if r.bad || tlen > 64 << 20 {
            return None;
        }
        total += tlen;
        e.push(E { tag: t, tlen, xf });
    }
    if r.i + comp > d.len() || total > 96 << 20 {
        return None;
    }
    let mut raw = Vec::with_capacity(total);
    brotli_decompressor::Decompressor::new(&d[r.i..r.i + comp], 4096).take(total as u64 + 1).read_to_end(&mut raw).ok()?;
    if raw.len() != total {
        return None;
    }
    let mut t: Vec<Tab> = Vec::with_capacity(nt);
    let mut off = 0;
    let (mut gi, mut li, mut hi, mut hheai) = (None, None, None, None);
    for (i, x) in e.iter().enumerate() {
        t.push(Tab { tag: x.tag, data: raw[off..off + x.tlen].to_vec() });
        if x.tag == tag(b"glyf") {
            gi = Some(i);
        }
        if x.tag == tag(b"loca") {
            li = Some(i);
        }
        if x.tag == tag(b"hmtx") {
            hi = Some(i);
        }
        if x.tag == tag(b"hhea") {
            hheai = Some(i);
        }
        off += x.tlen;
    }
    let mut xmin: Option<Vec<i16>> = None;
    if let Some(g) = gi.filter(|&g| e[g].xf) {
        let l = li?;
        let rg = rebuild_glyf(&t[g].data)?;
        t[g].data = rg.glyf;
        t[l].data = rg.loca;
        // head.indexToLocFormat precisa bater com a loca reconstruida
        for x in t.iter_mut() {
            if x.tag == tag(b"head") && x.data.len() >= 54 {
                x.data[50..52].copy_from_slice(&(rg.index_fmt as u16).to_be_bytes());
            }
        }
        xmin = Some(rg.xmin);
    }
    if let Some(h) = hi.filter(|&h| e[h].xf) {
        let xm = xmin.as_ref()?;
        let hh = hheai?;
        if t[hh].data.len() < 36 {
            return None;
        }
        let nhm = rd16(&t[hh].data[34..]) as usize;
        t[h].data = rebuild_hmtx(&t[h].data, nhm, xm.len(), xm)?;
    }
    Some(build_sfnt(flavor, &t))
}

/// Qualquer formato -> sfnt (None se nao e fonte).
pub fn decode(d: &[u8]) -> Option<Vec<u8>> {
    if d.len() < 12 {
        return None;
    }
    if &d[..4] == b"wOFF" {
        return woff1(d);
    }
    if &d[..4] == b"wOF2" {
        return woff2(d);
    }
    let v = rd32(d);
    if v == 0x0001_0000 || v == tag(b"OTTO") || v == tag(b"true") {
        return Some(d.to_vec());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_garbage() {
        assert!(decode(b"not a font at all").is_none());
        assert!(decode(b"wOF2\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0").is_none());
        let mut ttf = vec![0, 1, 0, 0];
        ttf.extend_from_slice(&[0; 12]);
        assert_eq!(decode(&ttf).unwrap().len(), 16);
    }
    #[test]
    fn sfnt_layout() {
        let s = build_sfnt(0x10000, &[Tab { tag: tag(b"abcd"), data: vec![1, 2, 3] }]);
        assert_eq!(s.len(), 12 + 16 + 4);
        assert_eq!(&s[12..16], b"abcd");
        assert_eq!(rd32(&s[24..]), 3);
    }
}
