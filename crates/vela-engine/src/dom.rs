//! Arvore DOM e parser HTML tolerante (portado de dom.c).
//!
//! Os nodos vivem num vetor do documento e se referem uns aos outros pelo id
//! (1-based; 0 = nenhum), que tambem e como o JavaScript se refere a eles.
//! O parser segue as regras do HTML5 que mais importam na pratica:
//! html/head/body implicitos, tags vazias, fechamento implicito (p, li, dd,
//! td, tr, option...), texto bruto em script/style/textarea/title, entidades.

use crate::css::{Sheet, Style};
use crate::paint::image::ImgRef;
use crate::util::{intern, intern_lower, is_ws, istarts_b, lower, push_cp, W1252};
use std::rc::Rc;

pub type NodeId = u32;
pub const NONE: NodeId = 0;
/// ids de ::before/::after gerados (vivem so ate o proximo estilo)
pub const PSEUDO_BIT: u32 = 1 << 31;

pub const N_ELEM: u8 = 1;
pub const N_TEXT: u8 = 3;
pub const N_COMMENT: u8 = 8;
pub const N_DOC: u8 = 9;
pub const N_FRAG: u8 = 11;

pub const NF_SCRIPT_DONE: u8 = 1;
pub const NF_JS_INSERTED: u8 = 2;
pub const NF_SHEET_TRIED: u8 = 4;
pub const NF_SHEET_DUP: u8 = 8;
pub const NF_PSEUDO: u8 = 16;
pub const NF_IMG_EVENT: u8 = 32;

#[derive(Clone, Debug)]
pub struct Attr {
    pub name: &'static str,
    pub value: String,
}

#[derive(Clone, Default)]
pub struct Node {
    pub typ: u8,
    pub hover: bool,
    pub flags: u8,
    pub id: NodeId,
    /// minusculo (elementos); "" nos outros
    pub tag: &'static str,
    pub text: String,
    pub attrs: Vec<Attr>,
    pub parent: NodeId,
    pub first: NodeId,
    pub last: NodeId,
    pub prev: NodeId,
    pub next: NodeId,
    /// estilo computado (None = sem caixa)
    pub cs: Option<Rc<Style>>,
    /// caixa da borda no ultimo layout
    pub bx: i32,
    pub by: i32,
    pub bw: i32,
    pub bh: i32,
    /// cache de medidas (min/max-content)
    pub mgen: u32,
    pub mmin: i32,
    pub mmax: i32,
    pub lgen: u32,
    pub defh: i32,
    pub defh_gen: u32,
    /// <input>/<textarea>: valor atual
    pub value: Option<String>,
    pub checked: bool,
    /// `checked` ja foi mudado (clique/JS): vale ele, nao o atributo
    pub touched: bool,
    pub img: Option<ImgRef>,
    pub sheet: Option<Rc<Sheet>>,
    pub sheet_hash: u32,
    pub pse: [NodeId; 2],
}

impl Node {
    /// checkbox/radio marcado
    pub fn is_checked(&self) -> bool {
        if self.touched {
            self.checked
        } else {
            self.attr("checked").is_some()
        }
    }
    pub fn attr(&self, name: &str) -> Option<&str> {
        if self.typ != N_ELEM {
            return None;
        }
        self.attrs.iter().find(|a| a.name == name).map(|a| a.value.as_str())
    }
    #[inline]
    pub fn is(&self, tag: &str) -> bool {
        self.typ == N_ELEM && self.tag == tag
    }
    #[inline]
    pub fn is_elem(&self) -> bool {
        self.typ == N_ELEM
    }
}

#[derive(Default)]
pub struct Doc {
    pub nodes: Vec<Node>,
    pub pseudo: Vec<Node>,
    pub root: NodeId,
    /// base para URLs relativas
    pub url: String,
    pub title: String,
    /// DOM mudou: refazer estilo e layout
    pub dirty: bool,
    /// folhas do autor, em ordem
    pub sheets: Vec<Rc<Sheet>>,
    pub sheets_gen: u32,
    /// campo de texto com foco
    pub focus: NodeId,
    /// sem <!doctype html>: modo de compatibilidade
    pub quirks: bool,
    /// identifica o documento (o indice de CSS e por documento)
    pub uid: u64,
}

impl Doc {
    pub fn new(url: &str) -> Doc {
        static UID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let uid = UID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut d = Doc { url: if url.is_empty() { "about:blank".into() } else { url.into() }, uid, ..Default::default() };
        d.root = d.new_node(N_DOC, Some("#document"));
        d
    }

    // ------------------------------------------------------------ acesso
    #[inline]
    pub fn n(&self, id: NodeId) -> &Node {
        if id & PSEUDO_BIT != 0 {
            &self.pseudo[(id & !PSEUDO_BIT) as usize - 1]
        } else {
            &self.nodes[id as usize - 1]
        }
    }
    #[inline]
    pub fn nm(&mut self, id: NodeId) -> &mut Node {
        if id & PSEUDO_BIT != 0 {
            &mut self.pseudo[(id & !PSEUDO_BIT) as usize - 1]
        } else {
            &mut self.nodes[id as usize - 1]
        }
    }
    pub fn get(&self, id: NodeId) -> Option<&Node> {
        if id == 0 {
            return None;
        }
        if id & PSEUDO_BIT != 0 {
            self.pseudo.get((id & !PSEUDO_BIT) as usize - 1)
        } else {
            self.nodes.get(id as usize - 1)
        }
    }
    pub fn valid(&self, id: NodeId) -> bool {
        id != 0 && id & PSEUDO_BIT == 0 && (id as usize) <= self.nodes.len()
    }
    pub fn nnodes(&self) -> usize {
        self.nodes.len()
    }
    #[inline]
    pub fn tag(&self, id: NodeId) -> &'static str {
        self.n(id).tag
    }
    #[inline]
    pub fn is(&self, id: NodeId, tag: &str) -> bool {
        id != 0 && self.n(id).is(tag)
    }
    #[inline]
    pub fn typ(&self, id: NodeId) -> u8 {
        self.n(id).typ
    }
    pub fn attr(&self, id: NodeId, name: &str) -> Option<&str> {
        if id == 0 {
            return None;
        }
        self.n(id).attr(name)
    }
    pub fn style(&self, id: NodeId) -> Option<&Rc<Style>> {
        self.n(id).cs.as_ref()
    }
    pub fn children(&self, id: NodeId) -> Children<'_> {
        Children { d: self, cur: self.n(id).first }
    }

    // ------------------------------------------------------------ criacao
    pub fn new_node(&mut self, typ: u8, tag: Option<&str>) -> NodeId {
        let id = self.nodes.len() as u32 + 1;
        let tag = match tag {
            Some(t) => {
                let t = crate::util::prefix_bytes(t, 63);
                intern_lower(t)
            }
            None => "",
        };
        self.nodes.push(Node { typ, tag, id, ..Default::default() });
        id
    }
    pub fn new_text(&mut self, s: &str) -> NodeId {
        let t = self.new_node(N_TEXT, None);
        self.nm(t).text = s.to_string();
        t
    }
    pub fn new_pseudo(&mut self, n: Node) -> NodeId {
        let id = (self.pseudo.len() as u32 + 1) | PSEUDO_BIT;
        self.pseudo.push(Node { id, ..n });
        id
    }

    // ------------------------------------------------------------ arvore
    pub fn remove(&mut self, c: NodeId) {
        let (p, prev, next) = {
            let n = self.n(c);
            (n.parent, n.prev, n.next)
        };
        if p == 0 {
            return;
        }
        if prev != 0 {
            self.nm(prev).next = next;
        } else {
            self.nm(p).first = next;
        }
        if next != 0 {
            self.nm(next).prev = prev;
        } else {
            self.nm(p).last = prev;
        }
        let n = self.nm(c);
        n.parent = 0;
        n.prev = 0;
        n.next = 0;
    }
    pub fn insert(&mut self, p: NodeId, c: NodeId, before: NodeId) {
        let mut before = before;
        if before != 0 && self.n(before).parent != p {
            before = 0;
        }
        if c == before || c == 0 || p == 0 {
            return;
        }
        // ciclo
        let mut a = p;
        while a != 0 {
            if a == c {
                return;
            }
            a = self.n(a).parent;
        }
        if self.n(c).typ == N_FRAG {
            while self.n(c).first != 0 {
                let k = self.n(c).first;
                self.remove(k);
                self.insert(p, k, before);
            }
            return;
        }
        self.remove(c);
        self.nm(c).parent = p;
        if before != 0 {
            let bp = self.n(before).prev;
            {
                let n = self.nm(c);
                n.next = before;
                n.prev = bp;
            }
            if bp != 0 {
                self.nm(bp).next = c;
            } else {
                self.nm(p).first = c;
            }
            self.nm(before).prev = c;
        } else {
            let last = self.n(p).last;
            {
                let n = self.nm(c);
                n.prev = last;
                n.next = 0;
            }
            if last != 0 {
                self.nm(last).next = c;
            } else {
                self.nm(p).first = c;
            }
            self.nm(p).last = c;
        }
    }
    #[inline]
    pub fn append(&mut self, p: NodeId, c: NodeId) {
        self.insert(p, c, 0)
    }

    pub fn set_attr(&mut self, n: NodeId, name: &str, value: &str) {
        let lname = intern_lower(crate::util::prefix_bytes(name, 63));
        let node = self.nm(n);
        if let Some(a) = node.attrs.iter_mut().find(|a| a.name == lname) {
            a.value = value.to_string();
            return;
        }
        node.attrs.push(Attr { name: lname, value: value.to_string() });
    }
    pub fn del_attr(&mut self, n: NodeId, name: &str) {
        let node = self.nm(n);
        if let Some(i) = node.attrs.iter().position(|a| a.name.eq_ignore_ascii_case(name)) {
            node.attrs.remove(i);
        }
    }

    /// Proximo nodo em pre-ordem dentro de `stop`.
    pub fn next_in_tree(&self, n: NodeId, stop: NodeId) -> NodeId {
        let f = self.n(n).first;
        if f != 0 {
            return f;
        }
        let mut n = n;
        while n != 0 && n != stop {
            let nx = self.n(n).next;
            if nx != 0 {
                return nx;
            }
            n = self.n(n).parent;
        }
        0
    }
    pub fn find(&self, root: NodeId, tag: &str) -> NodeId {
        let mut n = root;
        while n != 0 {
            if self.is(n, tag) {
                return n;
            }
            n = self.next_in_tree(n, root);
        }
        0
    }
    pub fn by_id(&self, root: NodeId, id: &str) -> NodeId {
        let mut n = root;
        while n != 0 {
            if self.n(n).attr("id") == Some(id) {
                return n;
            }
            n = self.next_in_tree(n, root);
        }
        0
    }
    pub fn html(&self) -> NodeId {
        self.find(self.root, "html")
    }
    /// diagnostico: arvore de caixas (tag#id.classes display x y w h), para
    /// comparar com o getBoundingClientRect de outro navegador
    pub fn dump_boxes(&self) -> String {
        let mut out = String::new();
        let mut st: Vec<(NodeId, usize)> = vec![(self.root, 0)];
        while let Some((n, depth)) = st.pop() {
            let nd = self.n(n);
            if nd.typ == N_ELEM {
                let Some(cs) = nd.cs.as_ref() else { continue };
                let mut sel = self.tag(n).to_string();
                if let Some(i) = self.attr(n, "id") {
                    sel.push('#');
                    sel.push_str(i);
                }
                if let Some(c) = self.attr(n, "class") {
                    for c in c.split_ascii_whitespace().take(4) {
                        sel.push('.');
                        sel.push_str(c);
                    }
                }
                out.push_str(&format!("{:w$}{sel} d{} {} {} {} {}\n", "", cs.display, nd.bx, nd.by, nd.bw, nd.bh, w = depth.min(60)));
            }
            let kids: Vec<NodeId> = self.children(n).collect();
            for &c in kids.iter().rev() {
                st.push((c, depth + 1));
            }
        }
        out
    }

    pub fn body(&self) -> NodeId {
        let html = self.html();
        if html == 0 {
            return 0;
        }
        self.children(html).find(|&c| self.is(c, "body") || self.is(c, "frameset")).unwrap_or(0)
    }
    pub fn head(&self) -> NodeId {
        let html = self.html();
        if html == 0 {
            return 0;
        }
        self.children(html).find(|&c| self.is(c, "head")).unwrap_or(0)
    }

    pub fn text_content(&self, n: NodeId, out: &mut String) {
        let node = self.n(n);
        if node.typ == N_TEXT || node.typ == N_COMMENT {
            out.push_str(&node.text);
            return;
        }
        let mut c = node.first;
        while c != 0 {
            if self.n(c).typ != N_COMMENT {
                self.text_content(c, out);
            }
            c = self.n(c).next;
        }
    }
    pub fn text_of(&self, n: NodeId) -> String {
        let mut s = String::new();
        self.text_content(n, &mut s);
        s
    }
    pub fn set_text(&mut self, n: NodeId, s: &str) {
        let t = self.n(n).typ;
        if t == N_TEXT || t == N_COMMENT {
            self.nm(n).text = s.to_string();
            return;
        }
        while self.n(n).first != 0 {
            let f = self.n(n).first;
            self.remove(f);
        }
        if !s.is_empty() {
            let t = self.new_text(s);
            self.append(n, t);
        }
    }

    pub fn clone_node(&mut self, n: NodeId, deep: bool) -> NodeId {
        let (typ, tag, text, attrs, value, checked) = {
            let o = self.n(n);
            (o.typ, o.tag, o.text.clone(), o.attrs.clone(), o.value.clone(), o.checked)
        };
        let c = self.new_node(typ, if tag.is_empty() { None } else { Some(tag) });
        {
            let cn = self.nm(c);
            cn.text = text;
            cn.attrs = attrs;
            cn.value = value;
            cn.checked = checked;
        }
        if deep {
            let kids: Vec<NodeId> = self.children(n).collect();
            for k in kids {
                let kc = self.clone_node(k, true);
                self.append(c, kc);
            }
        }
        c
    }

    pub fn serialize(&self, n: NodeId, out: &mut String, outer: bool) {
        let node = self.n(n);
        if node.typ == N_TEXT {
            let p = node.parent;
            if p != 0 && self.n(p).typ == N_ELEM && is_raw(self.n(p).tag) {
                out.push_str(&node.text);
            } else {
                escape(out, &node.text, false);
            }
            return;
        }
        if node.typ == N_COMMENT {
            out.push_str("<!--");
            out.push_str(&node.text);
            out.push_str("-->");
            return;
        }
        if outer && node.typ == N_ELEM {
            out.push('<');
            out.push_str(node.tag);
            for a in &node.attrs {
                out.push(' ');
                out.push_str(a.name);
                out.push_str("=\"");
                escape(out, &a.value, true);
                out.push('"');
            }
            out.push('>');
            if is_void(node.tag) {
                return;
            }
        }
        let mut c = node.first;
        while c != 0 {
            self.serialize(c, out, true);
            c = self.n(c).next;
        }
        if outer && node.typ == N_ELEM {
            out.push_str("</");
            out.push_str(node.tag);
            out.push('>');
        }
    }

    /// Remove os ::before/::after gerados no ultimo estilo.
    pub fn clear_pseudo(&mut self) {
        self.pseudo.clear();
    }

    /// Analisa um fragmento (innerHTML/insertAdjacentHTML) dentro de `parent`, antes de `before`.
    pub fn parse_into(&mut self, parent: NodeId, before: NodeId, src: &str) {
        let mut p = Parser::new(self, src, true);
        p.before = before;
        p.st.push(parent);
        p.parse();
        self.dirty = true;
    }
}

pub struct Children<'a> {
    d: &'a Doc,
    cur: NodeId,
}
impl Iterator for Children<'_> {
    type Item = NodeId;
    fn next(&mut self) -> Option<NodeId> {
        if self.cur == 0 {
            return None;
        }
        let c = self.cur;
        self.cur = self.d.n(c).next;
        Some(c)
    }
}

fn escape(b: &mut String, s: &str, attr: bool) {
    for c in s.chars() {
        match c {
            '&' => b.push_str("&amp;"),
            '<' if !attr => b.push_str("&lt;"),
            '>' if !attr => b.push_str("&gt;"),
            '"' if attr => b.push_str("&quot;"),
            '\u{A0}' => b.push_str("&nbsp;"),
            _ => b.push(c),
        }
    }
}

pub fn is_raw(t: &str) -> bool {
    matches!(t, "script" | "style" | "xmp" | "iframe" | "noembed" | "noframes" | "noscript")
}

const VOID_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr", "keygen", "basefont",
    "frame",
];
pub fn is_void(t: &str) -> bool {
    VOID_TAGS.contains(&t)
}

// ---------------------------------------------------------------- entidades
static ENT: &[(&str, u16)] = &[
    ("amp", b'&' as u16),
    ("lt", b'<' as u16),
    ("gt", b'>' as u16),
    ("quot", b'"' as u16),
    ("apos", b'\'' as u16),
    ("nbsp", 0xA0),
    ("iexcl", 0xA1),
    ("cent", 0xA2),
    ("pound", 0xA3),
    ("curren", 0xA4),
    ("yen", 0xA5),
    ("brvbar", 0xA6),
    ("sect", 0xA7),
    ("uml", 0xA8),
    ("copy", 0xA9),
    ("ordf", 0xAA),
    ("laquo", 0xAB),
    ("not", 0xAC),
    ("shy", 0xAD),
    ("reg", 0xAE),
    ("macr", 0xAF),
    ("deg", 0xB0),
    ("plusmn", 0xB1),
    ("sup2", 0xB2),
    ("sup3", 0xB3),
    ("acute", 0xB4),
    ("micro", 0xB5),
    ("para", 0xB6),
    ("middot", 0xB7),
    ("cedil", 0xB8),
    ("sup1", 0xB9),
    ("ordm", 0xBA),
    ("raquo", 0xBB),
    ("frac14", 0xBC),
    ("frac12", 0xBD),
    ("frac34", 0xBE),
    ("iquest", 0xBF),
    ("Agrave", 0xC0),
    ("Aacute", 0xC1),
    ("Acirc", 0xC2),
    ("Atilde", 0xC3),
    ("Auml", 0xC4),
    ("Aring", 0xC5),
    ("AElig", 0xC6),
    ("Ccedil", 0xC7),
    ("Egrave", 0xC8),
    ("Eacute", 0xC9),
    ("Ecirc", 0xCA),
    ("Euml", 0xCB),
    ("Igrave", 0xCC),
    ("Iacute", 0xCD),
    ("Icirc", 0xCE),
    ("Iuml", 0xCF),
    ("ETH", 0xD0),
    ("Ntilde", 0xD1),
    ("Ograve", 0xD2),
    ("Oacute", 0xD3),
    ("Ocirc", 0xD4),
    ("Otilde", 0xD5),
    ("Ouml", 0xD6),
    ("times", 0xD7),
    ("Oslash", 0xD8),
    ("Ugrave", 0xD9),
    ("Uacute", 0xDA),
    ("Ucirc", 0xDB),
    ("Uuml", 0xDC),
    ("Yacute", 0xDD),
    ("THORN", 0xDE),
    ("szlig", 0xDF),
    ("agrave", 0xE0),
    ("aacute", 0xE1),
    ("acirc", 0xE2),
    ("atilde", 0xE3),
    ("auml", 0xE4),
    ("aring", 0xE5),
    ("aelig", 0xE6),
    ("ccedil", 0xE7),
    ("egrave", 0xE8),
    ("eacute", 0xE9),
    ("ecirc", 0xEA),
    ("euml", 0xEB),
    ("igrave", 0xEC),
    ("iacute", 0xED),
    ("icirc", 0xEE),
    ("iuml", 0xEF),
    ("eth", 0xF0),
    ("ntilde", 0xF1),
    ("ograve", 0xF2),
    ("oacute", 0xF3),
    ("ocirc", 0xF4),
    ("otilde", 0xF5),
    ("ouml", 0xF6),
    ("divide", 0xF7),
    ("oslash", 0xF8),
    ("ugrave", 0xF9),
    ("uacute", 0xFA),
    ("ucirc", 0xFB),
    ("uuml", 0xFC),
    ("yacute", 0xFD),
    ("thorn", 0xFE),
    ("yuml", 0xFF),
    ("OElig", 0x152),
    ("oelig", 0x153),
    ("Scaron", 0x160),
    ("scaron", 0x161),
    ("Yuml", 0x178),
    ("fnof", 0x192),
    ("circ", 0x2C6),
    ("tilde", 0x2DC),
    ("Alpha", 0x391),
    ("Beta", 0x392),
    ("Gamma", 0x393),
    ("Delta", 0x394),
    ("Omega", 0x3A9),
    ("alpha", 0x3B1),
    ("beta", 0x3B2),
    ("gamma", 0x3B3),
    ("delta", 0x3B4),
    ("epsilon", 0x3B5),
    ("lambda", 0x3BB),
    ("mu", 0x3BC),
    ("pi", 0x3C0),
    ("sigma", 0x3C3),
    ("tau", 0x3C4),
    ("phi", 0x3C6),
    ("omega", 0x3C9),
    ("ensp", 0x2002),
    ("emsp", 0x2003),
    ("thinsp", 0x2009),
    ("zwnj", 0x200C),
    ("zwj", 0x200D),
    ("lrm", 0x200E),
    ("rlm", 0x200F),
    ("ndash", 0x2013),
    ("mdash", 0x2014),
    ("lsquo", 0x2018),
    ("rsquo", 0x2019),
    ("sbquo", 0x201A),
    ("ldquo", 0x201C),
    ("rdquo", 0x201D),
    ("bdquo", 0x201E),
    ("dagger", 0x2020),
    ("Dagger", 0x2021),
    ("bull", 0x2022),
    ("hellip", 0x2026),
    ("permil", 0x2030),
    ("prime", 0x2032),
    ("Prime", 0x2033),
    ("lsaquo", 0x2039),
    ("rsaquo", 0x203A),
    ("oline", 0x203E),
    ("frasl", 0x2044),
    ("euro", 0x20AC),
    ("trade", 0x2122),
    ("larr", 0x2190),
    ("uarr", 0x2191),
    ("rarr", 0x2192),
    ("darr", 0x2193),
    ("harr", 0x2194),
    ("lArr", 0x21D0),
    ("rArr", 0x21D2),
    ("hArr", 0x21D4),
    ("forall", 0x2200),
    ("part", 0x2202),
    ("exist", 0x2203),
    ("empty", 0x2205),
    ("nabla", 0x2207),
    ("isin", 0x2208),
    ("notin", 0x2209),
    ("prod", 0x220F),
    ("sum", 0x2211),
    ("minus", 0x2212),
    ("radic", 0x221A),
    ("infin", 0x221E),
    ("and", 0x2227),
    ("or", 0x2228),
    ("cap", 0x2229),
    ("cup", 0x222A),
    ("int", 0x222B),
    ("asymp", 0x2248),
    ("ne", 0x2260),
    ("equiv", 0x2261),
    ("le", 0x2264),
    ("ge", 0x2265),
    ("sub", 0x2282),
    ("sup", 0x2283),
    ("sdot", 0x22C5),
    ("loz", 0x25CA),
    ("spades", 0x2660),
    ("clubs", 0x2663),
    ("hearts", 0x2665),
    ("diams", 0x2666),
    ("check", 0x2713),
    ("star", 0x2606),
    ("starf", 0x2605),
];

/// Decodifica &...; em s[*i] (s[*i] == '&'); 0 se nao for entidade.
fn decode_entity(s: &[u8], i: &mut usize) -> u32 {
    let n = s.len();
    let mut j = *i + 1;
    let mut cp: u32 = 0;
    if j < n && s[j] == b'#' {
        j += 1;
        let hex = j < n && (s[j] == b'x' || s[j] == b'X');
        if hex {
            j += 1;
        }
        let start = j;
        while j < n && j - start < 8 {
            let c = lower(s[j]);
            if c.is_ascii_digit() {
                cp = cp * if hex { 16 } else { 10 } + (c - b'0') as u32;
            } else if hex && (b'a'..=b'f').contains(&c) {
                cp = cp * 16 + (c - b'a' + 10) as u32;
            } else {
                break;
            }
            j += 1;
        }
        if j == start {
            return 0;
        }
        if j < n && s[j] == b';' {
            j += 1;
        }
        if cp == 0 || cp > 0x10FFFF || (0xD800..0xE000).contains(&cp) {
            cp = 0xFFFD;
        }
        if (0x80..0xA0).contains(&cp) {
            cp = W1252[(cp - 0x80) as usize] as u32;
        }
    } else {
        let start = j;
        while j < n && j - start < 10 && s[j].is_ascii_alphanumeric() {
            j += 1;
        }
        let len = j - start;
        if len == 0 {
            return 0;
        }
        let name = &s[start..j];
        match ENT.iter().find(|(e, _)| e.as_bytes() == name) {
            Some((_, c)) => cp = *c as u32,
            None => return 0,
        }
        if j < n && s[j] == b';' {
            j += 1;
        } else if j < n && s[j] == b'=' {
            return 0; // "?a=1&times=2" em URLs
        }
    }
    *i = j;
    cp
}

pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'&' {
            let cp = decode_entity(b, &mut i);
            if cp != 0 {
                let mut tmp = String::new();
                push_cp(&mut tmp, cp);
                out.extend_from_slice(tmp.as_bytes());
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_default()
}

// -------------------------------------------------------------------- parser
const CLOSES_P: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "center",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "main",
    "menu",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "ul",
    "li",
    "dd",
    "dt",
    "listing",
    "xmp",
    "search",
];
const HEAD_TAGS: &[&str] = &["meta", "link", "title", "style", "script", "base", "noscript", "template"];
const SCOPE_STOP: &[&str] = &["table", "td", "th", "caption", "button", "html", "marquee", "object", "template"];
const MAXDEPTH: usize = 400;

struct Parser<'a> {
    d: &'a mut Doc,
    s: &'a [u8],
    src: &'a str,
    i: usize,
    st: Vec<NodeId>,
    html: NodeId,
    head: NodeId,
    body: NodeId,
    frag: bool,
    before: NodeId,
    text: Vec<u8>,
}

fn is_heading(t: &str) -> bool {
    let b = t.as_bytes();
    b.len() == 2 && b[0] == b'h' && (b'1'..=b'6').contains(&b[1])
}

impl<'a> Parser<'a> {
    fn new(d: &'a mut Doc, src: &'a str, frag: bool) -> Self {
        Parser { d, s: src.as_bytes(), src, i: 0, st: Vec::with_capacity(64), html: 0, head: 0, body: 0, frag, before: 0, text: Vec::new() }
    }
    fn cur(&self) -> NodeId {
        *self.st.last().unwrap()
    }
    fn ensure_body(&mut self) {
        if self.frag || self.body != 0 {
            return;
        }
        self.body = self.d.new_node(N_ELEM, Some("body"));
        self.d.append(self.html, self.body);
        self.st.truncate(1);
        self.st.push(self.body);
    }
    fn ensure_head(&mut self) -> NodeId {
        if self.head == 0 {
            self.head = self.d.new_node(N_ELEM, Some("head"));
            let f = self.d.n(self.html).first;
            self.d.insert(self.html, self.head, f);
        }
        self.head
    }
    fn insert_node(&mut self, parent: NodeId, c: NodeId) {
        if self.frag && parent == self.st[0] && self.before != 0 {
            self.d.insert(parent, c, self.before);
        } else {
            self.d.append(parent, c);
        }
    }
    fn flush_text(&mut self) {
        if self.text.is_empty() {
            return;
        }
        let allws = self.text.iter().all(|&c| is_ws(c));
        if !self.frag && self.body == 0 {
            if allws {
                self.text.clear();
                return;
            }
            self.ensure_body();
        }
        let parent = self.cur();
        let last = if self.frag && parent == self.st[0] && self.before != 0 { self.d.n(self.before).prev } else { self.d.n(parent).last };
        let txt = String::from_utf8_lossy(&self.text).into_owned();
        self.text.clear();
        if last != 0 && self.d.n(last).typ == N_TEXT {
            self.d.nm(last).text.push_str(&txt);
        } else {
            let t = self.d.new_text(&txt);
            self.insert_node(parent, t);
        }
    }
    fn pop_to(&mut self, idx: usize) {
        if idx >= 1 {
            self.st.truncate(idx);
        }
    }
    /// Procura `tag` aberta (de cima para baixo), sem atravessar os limites.
    fn find_open(&self, tag: &str, stops: Option<&[&str]>) -> Option<usize> {
        for k in (1..self.st.len()).rev() {
            let t = self.d.tag(self.st[k]);
            if t == tag {
                return Some(k);
            }
            if let Some(s) = stops {
                if s.contains(&t) {
                    return None;
                }
            }
        }
        None
    }
    fn close_p(&mut self) {
        if let Some(k) = self.find_open("p", Some(SCOPE_STOP)) {
            self.pop_to(k);
        }
    }
    fn start_tag(&mut self, tag: &'static str, attrs: &[(&'static str, String)], selfclose: bool) {
        if tag == "html" {
            if !self.frag {
                for (n, v) in attrs {
                    if self.d.attr(self.html, n).is_none() {
                        self.d.set_attr(self.html, n, v);
                    }
                }
            }
            return;
        }
        if tag == "head" {
            if !self.frag {
                self.ensure_head();
            }
            return;
        }
        if tag == "body" || tag == "frameset" {
            if self.frag {
                return;
            }
            self.ensure_body();
            for (n, v) in attrs {
                if self.d.attr(self.body, n).is_none() {
                    self.d.set_attr(self.body, n, v);
                }
            }
            return;
        }

        let parent = if !self.frag && self.body == 0 && HEAD_TAGS.contains(&tag) {
            self.ensure_head()
        } else {
            self.ensure_body();
            if CLOSES_P.contains(&tag) {
                self.close_p();
            }
            match tag {
                "li" => {
                    for k in (1..self.st.len()).rev() {
                        let t = self.d.tag(self.st[k]);
                        if t == "li" {
                            self.pop_to(k);
                            break;
                        }
                        if t == "ul" || t == "ol" || t == "menu" || SCOPE_STOP.contains(&t) {
                            break;
                        }
                    }
                }
                "dd" | "dt" => {
                    for k in (1..self.st.len()).rev() {
                        let t = self.d.tag(self.st[k]);
                        if t == "dd" || t == "dt" {
                            self.pop_to(k);
                            break;
                        }
                        if t == "dl" || SCOPE_STOP.contains(&t) {
                            break;
                        }
                    }
                }
                "option" => {
                    if self.d.is(self.cur(), "option") && self.st.len() > 1 {
                        self.st.pop();
                    }
                }
                "optgroup" => {
                    if self.d.is(self.cur(), "option") && self.st.len() > 1 {
                        self.st.pop();
                    }
                    if self.d.is(self.cur(), "optgroup") && self.st.len() > 1 {
                        self.st.pop();
                    }
                }
                "tr" => {
                    if let Some(k) = self.find_open("table", None) {
                        while self.st.len() - 1 > k {
                            let c = self.cur();
                            if self.d.is(c, "tbody") || self.d.is(c, "thead") || self.d.is(c, "tfoot") {
                                break;
                            }
                            self.st.pop();
                        }
                    }
                }
                "td" | "th" => {
                    if let Some(k) = self.find_open("table", None) {
                        for j in (k + 1..self.st.len()).rev() {
                            if self.d.is(self.st[j], "td") || self.d.is(self.st[j], "th") {
                                self.pop_to(j);
                                break;
                            }
                        }
                        let c = self.cur();
                        if self.d.is(c, "table") || self.d.is(c, "tbody") || self.d.is(c, "thead") || self.d.is(c, "tfoot") {
                            let tr = self.d.new_node(N_ELEM, Some("tr"));
                            self.insert_node(c, tr);
                            if self.st.len() < MAXDEPTH {
                                self.st.push(tr);
                            }
                        }
                    }
                }
                "tbody" | "thead" | "tfoot" => {
                    if let Some(k) = self.find_open("table", None) {
                        self.pop_to(k + 1);
                    }
                }
                "a" => {
                    if let Some(k) = self.find_open("a", Some(SCOPE_STOP)) {
                        self.pop_to(k);
                    }
                }
                "button" => {
                    if let Some(k) = self.find_open("button", Some(SCOPE_STOP)) {
                        self.pop_to(k);
                    }
                }
                _ if is_heading(tag) && is_heading(self.d.tag(self.cur())) && self.st.len() > 1 => {
                    self.st.pop();
                }
                _ => {}
            }
            self.cur()
        };
        let e = self.d.new_node(N_ELEM, Some(tag));
        for (n, v) in attrs {
            self.d.nm(e).attrs.push(Attr { name: n, value: v.clone() });
        }
        self.insert_node(parent, e);
        if is_void(tag) || selfclose {
            return;
        }
        if parent == self.head && self.head != 0 {
            return;
        }
        if self.st.len() < MAXDEPTH {
            self.st.push(e);
        }
    }
    fn end_tag(&mut self, tag: &'static str) {
        if tag == "html" || tag == "body" || tag == "head" {
            return;
        }
        if tag == "br" {
            self.start_tag("br", &[], true);
            return;
        }
        if tag == "p" {
            self.close_p();
            return;
        }
        let table_like = matches!(tag, "table" | "tr" | "td" | "th" | "tbody" | "thead" | "tfoot" | "caption");
        const STOPS: &[&str] = &["table", "td", "th", "caption", "html"];
        if let Some(k) = self.find_open(tag, if table_like { None } else { Some(STOPS) }) {
            self.pop_to(k);
        }
    }
    /// Le o conteudo de um elemento de texto bruto ate </tag>.
    fn raw_text(&mut self, e: NodeId, rcdata: bool) {
        let s = self.s;
        let n = s.len();
        let i = self.i;
        let tag = self.d.tag(e);
        let tl = tag.len();
        let mut end = n;
        let mut next = n;
        let mut k = i;
        while k + 1 + tl < n {
            if s[k] == b'<' && s[k + 1] == b'/' && istarts_b(&s[k + 2..], tag) {
                let c = if k + 2 + tl < n { s[k + 2 + tl] } else { b'>' };
                if c == b'>' || is_ws(c) || c == b'/' {
                    end = k;
                    next = k + 2 + tl;
                    while next < n && s[next] != b'>' {
                        next += 1;
                    }
                    if next < n {
                        next += 1;
                    }
                    break;
                }
            }
            k += 1;
        }
        if end > i {
            let raw = safe_slice(self.src, i, end);
            let t = if rcdata { decode_entities(raw) } else { raw.to_string() };
            let tn = self.d.new_text(&t);
            self.d.append(e, tn);
        }
        self.i = next;
    }

    fn parse(&mut self) {
        let s = self.s;
        let n = s.len();
        let mut attrs: Vec<(&'static str, String)> = Vec::with_capacity(16);
        while self.i < n {
            let i = self.i;
            let mut c = s[i];
            if c != b'<' {
                if c == b'&' {
                    let cp = decode_entity(s, &mut self.i);
                    if cp != 0 {
                        let mut t = String::new();
                        push_cp(&mut t, cp);
                        self.text.extend_from_slice(t.as_bytes());
                        continue;
                    }
                }
                if c == b'\r' {
                    if i + 1 < n && s[i + 1] == b'\n' {
                        self.i += 1;
                        continue;
                    }
                    c = b'\n';
                }
                self.text.push(if c == 0 { b' ' } else { c });
                self.i += 1;
                continue;
            }
            // comentario
            if i + 3 < n && s[i + 1] == b'!' && s[i + 2] == b'-' && s[i + 3] == b'-' {
                self.flush_text();
                let mut j = i + 4;
                while j + 2 < n && !(s[j] == b'-' && s[j + 1] == b'-' && s[j + 2] == b'>') {
                    j += 1;
                }
                if self.body != 0 || self.frag {
                    let cm = self.d.new_node(N_COMMENT, None);
                    let e = j.min(n).max(i + 4);
                    self.d.nm(cm).text = safe_slice(self.src, i + 4, e).to_string();
                    let cur = self.cur();
                    self.insert_node(cur, cm);
                }
                self.i = if j + 3 < n { j + 3 } else { n };
                continue;
            }
            if i + 1 < n && (s[i + 1] == b'!' || s[i + 1] == b'?') {
                self.flush_text();
                let mut j = i + 2;
                while j < n && s[j] != b'>' {
                    j += 1;
                }
                self.i = j + 1;
                continue;
            }
            let close = i + 1 < n && s[i + 1] == b'/';
            let mut j = i + 1 + close as usize;
            if j >= n || !s[j].is_ascii_alphabetic() {
                if close {
                    while j < n && s[j] != b'>' {
                        j += 1;
                    }
                    self.i = j + 1;
                    continue;
                }
                self.text.push(b'<');
                self.i += 1;
                continue;
            }
            self.flush_text();
            let t0 = j;
            while j < n && !is_ws(s[j]) && s[j] != b'>' && s[j] != b'/' {
                j += 1;
            }
            let tag = intern_lower(crate::util::prefix_bytes(safe_slice(self.src, t0, j), 63));
            attrs.clear();
            let mut selfclose = false;
            loop {
                while j < n && (is_ws(s[j]) || (s[j] == b'/' && !(j + 1 < n && s[j + 1] == b'>'))) {
                    j += 1;
                }
                if j >= n {
                    break;
                }
                if s[j] == b'>' {
                    j += 1;
                    break;
                }
                if s[j] == b'/' && j + 1 < n && s[j + 1] == b'>' {
                    selfclose = true;
                    j += 2;
                    break;
                }
                let a0 = j;
                while j < n && !is_ws(s[j]) && s[j] != b'=' && s[j] != b'>' && !(s[j] == b'/' && j + 1 < n && s[j + 1] == b'>') {
                    j += 1;
                }
                if j == a0 {
                    j += 1;
                    continue;
                }
                let name_raw = safe_slice(self.src, a0, j);
                while j < n && is_ws(s[j]) {
                    j += 1;
                }
                let mut value = String::new();
                if j < n && s[j] == b'=' {
                    j += 1;
                    while j < n && is_ws(s[j]) {
                        j += 1;
                    }
                    let (v0, v1);
                    if j < n && (s[j] == b'"' || s[j] == b'\'') {
                        let q = s[j];
                        j += 1;
                        v0 = j;
                        while j < n && s[j] != q {
                            j += 1;
                        }
                        v1 = j;
                        if j < n {
                            j += 1;
                        }
                    } else {
                        v0 = j;
                        while j < n && !is_ws(s[j]) && s[j] != b'>' {
                            j += 1;
                        }
                        v1 = j;
                    }
                    value = decode_entities(safe_slice(self.src, v0, v1));
                }
                if attrs.len() < 64 && !close {
                    let name = intern_lower(crate::util::prefix_bytes(name_raw, 63));
                    if !attrs.iter().any(|(a, _)| *a == name) {
                        attrs.push((name, value));
                    }
                }
            }
            self.i = j;
            if close {
                self.end_tag(tag);
                continue;
            }
            self.start_tag(tag, &attrs, selfclose);
            let raw = is_raw(tag);
            let rc = tag == "textarea" || tag == "title";
            if (raw || rc) && !selfclose {
                let par = if !self.frag && self.body == 0 { self.head } else { self.cur() };
                let mut e = 0;
                if par != 0 && self.d.is(par, tag) {
                    e = par;
                } else if par != 0 {
                    let last =
                        if self.frag && par == self.st[0] && self.before != 0 { self.d.n(self.before).prev } else { self.d.n(par).last };
                    if last != 0 && self.d.is(last, tag) {
                        e = last;
                    }
                }
                if e != 0 {
                    self.raw_text(e, rc);
                    if self.st.len() > 1 && self.cur() == e {
                        self.st.pop();
                    }
                }
            }
        }
        self.flush_text();
    }
}

/// Fatia por bytes ajustando para fronteiras de caractere.
fn safe_slice(s: &str, a: usize, b: usize) -> &str {
    let mut a = a.min(s.len());
    let mut b = b.min(s.len());
    while a > 0 && !s.is_char_boundary(a) {
        a -= 1;
    }
    while b < s.len() && !s.is_char_boundary(b) {
        b += 1;
    }
    if b < a {
        return "";
    }
    &s[a..b]
}

/// Analisa um documento inteiro.
pub fn parse_html(src: &str, url: &str) -> Doc {
    let mut d = Doc::new(url);
    // modo quirks: o documento nao comeca com <!doctype html>
    {
        let b = src.as_bytes();
        let mut i = 0;
        if b.len() >= 3 && b[0] == 0xEF && b[1] == 0xBB && b[2] == 0xBF {
            i = 3;
        }
        loop {
            while i < b.len() && is_ws(b[i]) {
                i += 1;
            }
            if i + 4 < b.len() && &b[i..i + 4] == b"<!--" {
                match src[i..].find("-->") {
                    Some(e) => {
                        i += e + 3;
                        continue;
                    }
                    None => break,
                }
            }
            break;
        }
        d.quirks = !(i + 14 <= b.len() && istarts_b(&b[i..], "<!doctype html"));
    }
    let root = d.root;
    let html = d.new_node(N_ELEM, Some("html"));
    d.append(root, html);
    {
        let mut p = Parser::new(&mut d, src, false);
        p.html = html;
        p.st.push(html);
        p.parse();
        p.ensure_head();
        p.ensure_body();
    }
    // <title> e <base href>
    let t = d.find(d.root, "title");
    if t != 0 {
        let raw = d.text_of(t);
        let mut title = String::new();
        let mut sp = true;
        for c in raw.chars() {
            if title.len() >= 250 {
                break;
            }
            if c.is_ascii() && is_ws(c as u8) {
                if !sp {
                    title.push(' ');
                }
                sp = true;
            } else {
                title.push(c);
                sp = false;
            }
        }
        d.title = title.trim_end().to_string();
    }
    let base = d.find(d.root, "base");
    if let Some(bh) = d.attr(base, "href") {
        if !bh.is_empty() {
            if let Some(u) = crate::url::resolve(&d.url, bh) {
                d.url = u;
            }
        }
    }
    let _ = intern; // (mantem o import usado em todas as configuracoes)
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn implicit_structure() {
        let d = parse_html("<!doctype html><title>Oi  mundo</title><p>um<p>dois<ul><li>a<li>b</ul>&amp;&copy;", "http://x/");
        assert!(!d.quirks);
        assert_eq!(d.title, "Oi mundo");
        let body = d.body();
        assert!(body != 0);
        let ps: Vec<_> = d.children(body).filter(|&c| d.is(c, "p")).collect();
        assert_eq!(ps.len(), 2);
        let ul = d.find(body, "ul");
        assert_eq!(d.children(ul).filter(|&c| d.is(c, "li")).count(), 2);
        assert!(d.text_of(body).contains("&©"));
    }
    #[test]
    fn raw_and_tables() {
        let d = parse_html("<script>if(a<b){}</script><table><td>1<td>2</table>", "http://x/");
        let s = d.find(d.root, "script");
        assert_eq!(d.text_of(s), "if(a<b){}");
        let tr = d.find(d.root, "tr");
        assert!(tr != 0);
        assert_eq!(d.children(tr).count(), 2);
        let mut out = String::new();
        d.serialize(d.find(d.root, "table"), &mut out, true);
        assert!(out.starts_with("<table><tr><td>1</td>"));
    }
    #[test]
    fn fragment() {
        let mut d = parse_html("<div id=a><b>x</b></div>", "http://x/");
        let a = d.by_id(d.root, "a");
        let b = d.n(a).first;
        d.parse_into(a, b, "<i>y</i>z");
        let mut out = String::new();
        d.serialize(a, &mut out, false);
        assert_eq!(out, "<i>y</i>z<b>x</b>");
    }
}
