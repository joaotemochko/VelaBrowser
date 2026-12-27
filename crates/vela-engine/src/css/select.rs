//! Seletores: tipo, *, #id, .classe, [atributo op valor], combinadores
//! (espaco > + ~) e pseudo-classes estruturais (:nth-child, :not, :is...).

use crate::dom::{Doc, NodeId, N_DOC, N_ELEM, N_TEXT};
use crate::util::{intern_lower, is_ws, lower, push_cp};

pub const AT_EXISTS: u8 = 0;
pub const AT_EQ: u8 = 1;
pub const AT_INCL: u8 = 2;
pub const AT_DASH: u8 = 3;
pub const AT_PREFIX: u8 = 4;
pub const AT_SUFFIX: u8 = 5;
pub const AT_SUBSTR: u8 = 6;

pub const PS_FIRST: u16 = 1;
pub const PS_LAST: u16 = 2;
pub const PS_ONLY: u16 = 4;
pub const PS_ROOT: u16 = 8;
pub const PS_EMPTY: u16 = 16;
pub const PS_LINK: u16 = 32;
pub const PS_FIRST_T: u16 = 64;
pub const PS_LAST_T: u16 = 128;
pub const PS_ONLY_T: u16 = 256;
pub const PS_CHECKED: u16 = 512;
pub const PS_DISABLED: u16 = 1024;
pub const PS_ENABLED: u16 = 2048;
pub const PS_NEVER: u16 = 4096;
pub const PS_HOVER: u16 = 8192;

#[derive(Clone, Debug)]
pub struct ASel {
    pub name: &'static str,
    pub val: String,
    pub op: u8,
    pub icase: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Comp {
    pub tag: Option<&'static str>,
    pub id: Option<String>,
    pub cls: Vec<String>,
    pub at: Vec<ASel>,
    pub ps: u16,
    pub nth_kind: u8,
    pub nth_a: i32,
    pub nth_b: i32,
    pub nots: Vec<SelList>,
    pub is_: Option<SelList>,
    /// pseudo-elemento: 1 ::before, 2 ::after
    pub pe: u8,
    /// combinador com o composto a esquerda (0 no primeiro)
    pub comb: u8,
}

#[derive(Clone, Debug)]
pub struct Sel {
    pub c: Vec<Comp>,
    pub spec: u32,
    pub pe: u8,
}
pub type SelList = Vec<Sel>;

pub(crate) struct Rd<'a> {
    pub s: &'a [u8],
    pub i: usize,
}

impl Rd<'_> {
    #[inline]
    fn peek(&self) -> u8 {
        if self.i < self.s.len() {
            self.s[self.i]
        } else {
            0
        }
    }
    #[inline]
    fn at(&self, k: usize) -> u8 {
        if self.i + k < self.s.len() {
            self.s[self.i + k]
        } else {
            0
        }
    }
    fn skip_ws(&mut self) {
        while self.i < self.s.len() && is_ws(self.s[self.i]) {
            self.i += 1;
        }
    }
}

#[inline]
pub fn ident_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'-' || c == b'_' || c >= 0x80 || c == b'\\'
}

/// Le um identificador (com escapes \: e \31 ).
pub(crate) fn read_ident(r: &mut Rd<'_>) -> Option<String> {
    let mut buf: Vec<u8> = Vec::new();
    while r.i < r.s.len() && ident_char(r.s[r.i]) {
        let c = r.s[r.i];
        if c == b'\\' && r.i + 1 < r.s.len() {
            r.i += 1;
            let mut hex: u32 = 0;
            let mut hn = 0;
            while hn < 6 && r.i < r.s.len() {
                let h = lower(r.s[r.i]);
                if h.is_ascii_digit() {
                    hex = hex * 16 + (h - b'0') as u32;
                } else if (b'a'..=b'f').contains(&h) {
                    hex = hex * 16 + (h - b'a' + 10) as u32;
                } else {
                    break;
                }
                hn += 1;
                r.i += 1;
            }
            if hn > 0 {
                if r.i < r.s.len() && r.s[r.i] == b' ' {
                    r.i += 1;
                }
                if buf.len() < 250 {
                    let mut t = String::new();
                    push_cp(&mut t, hex);
                    buf.extend_from_slice(t.as_bytes());
                }
            } else {
                if buf.len() < 255 {
                    buf.push(r.s[r.i]);
                }
                r.i += 1;
            }
            continue;
        }
        if buf.len() < 255 {
            buf.push(c);
        }
        r.i += 1;
    }
    if buf.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn parse_nth(s: &[u8]) -> (i32, i32) {
    let t: String = s.iter().filter(|c| !is_ws(**c)).map(|&c| lower(c) as char).take(63).collect();
    if t == "odd" {
        return (2, 1);
    }
    if t == "even" {
        return (2, 0);
    }
    match t.find('n') {
        None => (0, crate::util::atoi(&t)),
        Some(np) => {
            let a_s = &t[..np];
            let a = if a_s.is_empty() || a_s == "+" {
                1
            } else if a_s == "-" {
                -1
            } else {
                crate::util::atoi(a_s)
            };
            (a, crate::util::atoi(&t[np + 1..]))
        }
    }
}

/// Um composto; None se invalido (ex.: pseudo-elemento desconhecido).
fn parse_comp(r: &mut Rd<'_>, spec: &mut u32) -> Option<Comp> {
    let mut c = Comp::default();
    let mut any = false;
    if r.peek() == b'*' {
        r.i += 1;
        any = true;
    } else if r.i < r.s.len() && ident_char(r.peek()) && !r.peek().is_ascii_digit() && (r.peek() != b'-' || ident_char(r.at(1))) {
        if let Some(t) = read_ident(r) {
            c.tag = Some(intern_lower(&t));
            *spec += 1;
            any = true;
        }
    }
    if r.peek() == b'|' {
        // namespace: svg|rect
        r.i += 1;
        if r.peek() == b'*' {
            r.i += 1;
            c.tag = None;
        } else {
            c.tag = read_ident(r).map(|t| intern_lower(&t));
        }
    }
    loop {
        if r.i >= r.s.len() {
            break;
        }
        let ch = r.peek();
        if ch == b'#' {
            r.i += 1;
            c.id = Some(read_ident(r)?);
            *spec += 1 << 16;
            any = true;
        } else if ch == b'.' {
            r.i += 1;
            let cl = read_ident(r)?;
            if c.cls.len() < 8 {
                c.cls.push(cl);
            }
            *spec += 1 << 8;
            any = true;
        } else if ch == b'[' {
            r.i += 1;
            r.skip_ws();
            let name = intern_lower(&read_ident(r)?);
            r.skip_ws();
            let mut a = ASel { name, val: String::new(), op: AT_EXISTS, icase: false };
            if r.i < r.s.len() && r.peek() != b']' {
                let o = r.peek();
                if o == b'=' {
                    a.op = AT_EQ;
                    r.i += 1;
                } else if r.at(1) == b'=' {
                    a.op = match o {
                        b'~' => AT_INCL,
                        b'|' => AT_DASH,
                        b'^' => AT_PREFIX,
                        b'$' => AT_SUFFIX,
                        b'*' => AT_SUBSTR,
                        _ => return None,
                    };
                    r.i += 2;
                } else {
                    return None;
                }
                r.skip_ws();
                if r.peek() == b'"' || r.peek() == b'\'' {
                    let q = r.peek();
                    r.i += 1;
                    let v0 = r.i;
                    while r.i < r.s.len() && r.s[r.i] != q {
                        r.i += 1;
                    }
                    a.val = String::from_utf8_lossy(&r.s[v0..r.i]).into_owned();
                    r.i += 1;
                } else {
                    a.val = read_ident(r).unwrap_or_default();
                }
                r.skip_ws();
                if r.peek() == b'i' || r.peek() == b'I' {
                    a.icase = true;
                    r.i += 1;
                } else if r.peek() == b's' || r.peek() == b'S' {
                    r.i += 1;
                }
                r.skip_ws();
            }
            if r.peek() != b']' {
                return None;
            }
            r.i += 1;
            c.at.push(a);
            *spec += 1 << 8;
            any = true;
        } else if ch == b':' {
            r.i += 1;
            let dbl = r.peek() == b':';
            if dbl {
                r.i += 1;
            }
            let p = read_ident(r)?.to_ascii_lowercase();
            any = true;
            if p == "before" || p == "after" {
                if c.pe != 0 {
                    return None;
                }
                c.pe = if p.starts_with('b') { 1 } else { 2 };
                *spec += 1;
                continue;
            }
            if dbl || c.pe != 0 {
                return None; // outros pseudo-elementos (::marker, ::placeholder...)
            }
            if r.peek() == b'(' {
                r.i += 1;
                let a0 = r.i;
                let mut depth = 1;
                if matches!(p.as_str(), "not" | "is" | "where" | "matches" | "-webkit-any" | "-moz-any") {
                    let inner = parse_sel_list(r, b')');
                    if r.peek() == b')' {
                        r.i += 1;
                    }
                    if inner.is_empty() {
                        return None;
                    }
                    let mx = inner.iter().map(|s| s.spec).max().unwrap_or(0);
                    if p == "not" {
                        if c.nots.len() < 4 {
                            c.nots.push(inner);
                        }
                        *spec += mx;
                    } else {
                        c.is_ = Some(inner);
                        if p != "where" {
                            *spec += mx;
                        }
                    }
                    continue;
                }
                while r.i < r.s.len() && depth > 0 {
                    if r.s[r.i] == b'(' {
                        depth += 1;
                    } else if r.s[r.i] == b')' {
                        depth -= 1;
                    }
                    r.i += 1;
                }
                let a1 = r.i.saturating_sub(1).max(a0);
                match p.as_str() {
                    "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type" => {
                        c.nth_kind = match p.as_str() {
                            "nth-child" => 1,
                            "nth-last-child" => 2,
                            "nth-of-type" => 3,
                            _ => 4,
                        };
                        let mut e = a0;
                        while e < a1 && !(r.s[e] == b' ' && e + 2 < r.s.len() && r.s[e + 1] == b'o' && r.s[e + 2] == b'f') {
                            e += 1;
                        }
                        let (a, b) = parse_nth(&r.s[a0..e]);
                        c.nth_a = a;
                        c.nth_b = b;
                    }
                    "lang" | "dir" | "has" | "host" | "host-context" | "state" => c.ps |= PS_NEVER,
                    _ => return None,
                }
                *spec += 1 << 8;
                continue;
            }
            *spec += 1 << 8;
            c.ps |= match p.as_str() {
                "first-child" => PS_FIRST,
                "last-child" => PS_LAST,
                "only-child" => PS_ONLY,
                "first-of-type" => PS_FIRST_T,
                "last-of-type" => PS_LAST_T,
                "only-of-type" => PS_ONLY_T,
                "root" => PS_ROOT,
                "empty" => PS_EMPTY,
                "link" | "any-link" => PS_LINK,
                "checked" => PS_CHECKED,
                "disabled" => PS_DISABLED,
                "enabled" => PS_ENABLED,
                "hover" => PS_HOVER,
                "visited" | "active" | "focus" | "focus-within" | "focus-visible" | "target" | "placeholder-shown" | "invalid"
                | "valid" | "required" | "optional" | "read-only" | "read-write" | "indeterminate" | "default" | "defined"
                | "fullscreen" | "modal" | "autofill" | "-webkit-autofill" | "popover-open" | "user-invalid" | "open" | "scope" => PS_NEVER,
                _ => return None,
            };
        } else {
            break;
        }
    }
    if any {
        Some(c)
    } else {
        None
    }
}

/// Uma lista de seletores separada por virgulas, ate `end` (0 = fim).
pub(crate) fn parse_sel_list(r: &mut Rd<'_>, end: u8) -> SelList {
    let mut out = Vec::new();
    loop {
        r.skip_ws();
        let mut comps: Vec<Comp> = Vec::new();
        let mut spec = 0u32;
        let mut ok = true;
        let mut comb = 0u8;
        loop {
            while r.i < r.s.len() && is_ws(r.s[r.i]) {
                r.i += 1;
                if !comps.is_empty() && comb == 0 {
                    comb = b' ';
                }
            }
            if r.i >= r.s.len() {
                break;
            }
            let ch = r.peek();
            if ch == b',' || (end != 0 && ch == end) {
                break;
            }
            if ch == b'>' || ch == b'+' || ch == b'~' {
                if comps.is_empty() {
                    ok = false;
                }
                comb = ch;
                r.i += 1;
                continue;
            }
            if comps.len() == 24 {
                ok = false;
                break;
            }
            if comps.last().is_some_and(|c| c.pe != 0) {
                ok = false;
                break;
            }
            match parse_comp(r, &mut spec) {
                Some(mut c) => {
                    c.comb = if comps.is_empty() {
                        0
                    } else if comb != 0 {
                        comb
                    } else {
                        b' '
                    };
                    comps.push(c);
                    comb = 0;
                }
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok {
            // pula o resto deste seletor (respeitando parenteses)
            let mut depth = 0i32;
            while r.i < r.s.len() {
                let ch = r.s[r.i];
                if ch == b'(' || ch == b'[' {
                    depth += 1;
                } else if ch == b')' || ch == b']' {
                    if depth == 0 && end == b')' {
                        break;
                    }
                    depth -= 1;
                } else if depth == 0 && (ch == b',' || (end != 0 && ch == end)) {
                    break;
                }
                r.i += 1;
            }
        } else if !comps.is_empty() {
            let pe = comps.last().unwrap().pe;
            out.push(Sel { c: comps, spec, pe });
        }
        if r.peek() == b',' {
            r.i += 1;
            continue;
        }
        break;
    }
    out
}

pub fn parse_selectors(s: &str) -> SelList {
    let mut r = Rd { s: s.as_bytes(), i: 0 };
    parse_sel_list(&mut r, 0)
}

// ------------------------------------------------------------------ casamento
#[inline]
pub fn prev_elem(d: &Doc, n: NodeId) -> NodeId {
    let mut n = d.n(n).prev;
    while n != 0 {
        if d.n(n).typ == N_ELEM {
            return n;
        }
        n = d.n(n).prev;
    }
    0
}
#[inline]
pub fn next_elem(d: &Doc, n: NodeId) -> NodeId {
    let mut n = d.n(n).next;
    while n != 0 {
        if d.n(n).typ == N_ELEM {
            return n;
        }
        n = d.n(n).next;
    }
    0
}
#[inline]
pub fn parent_elem(d: &Doc, n: NodeId) -> NodeId {
    let p = d.n(n).parent;
    if p != 0 && d.n(p).typ == N_ELEM {
        p
    } else {
        0
    }
}

pub fn has_class(v: &str, cls: &str) -> bool {
    v.split(|c: char| c.is_ascii() && is_ws(c as u8)).any(|t| t == cls)
}

fn cmp_eq(a: &str, b: &str, icase: bool) -> bool {
    if icase {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

fn attr_match(d: &Doc, n: NodeId, a: &ASel) -> bool {
    let v = match d.n(n).attr(a.name) {
        Some(v) => v,
        None => return false,
    };
    let al = a.val.len();
    let vb = v.as_bytes();
    let ab = a.val.as_bytes();
    let eqb = |x: &[u8], y: &[u8]| if a.icase { x.eq_ignore_ascii_case(y) } else { x == y };
    match a.op {
        AT_EXISTS => true,
        AT_EQ => cmp_eq(v, &a.val, a.icase),
        AT_PREFIX => al > 0 && vb.len() >= al && eqb(&vb[..al], ab),
        AT_SUFFIX => al > 0 && vb.len() >= al && eqb(&vb[vb.len() - al..], ab),
        AT_SUBSTR => al > 0 && vb.len() >= al && (0..=vb.len() - al).any(|i| eqb(&vb[i..i + al], ab)),
        AT_DASH => (vb.len() == al || (vb.len() > al && vb[al] == b'-')) && vb.len() >= al && eqb(&vb[..al], ab),
        AT_INCL => v.split(|c: char| c.is_ascii() && is_ws(c as u8)).any(|t| cmp_eq(t, &a.val, a.icase)),
        _ => false,
    }
}

fn nth_ok(a: i32, b: i32, idx: i32) -> bool {
    if a == 0 {
        return idx == b;
    }
    let d = idx - b;
    if d % a != 0 {
        return false;
    }
    d / a >= 0
}

pub fn match_comp(d: &Doc, e: NodeId, c: &Comp) -> bool {
    let node = d.n(e);
    if let Some(t) = c.tag {
        if node.tag != t {
            return false;
        }
    }
    if let Some(id) = &c.id {
        if node.attr("id") != Some(id.as_str()) {
            return false;
        }
    }
    if !c.cls.is_empty() {
        let v = match node.attr("class") {
            Some(v) => v,
            None => return false,
        };
        if !c.cls.iter().all(|k| has_class(v, k)) {
            return false;
        }
    }
    if !c.at.iter().all(|a| attr_match(d, e, a)) {
        return false;
    }
    let ps = c.ps;
    if ps != 0 {
        if ps & PS_NEVER != 0 {
            return false;
        }
        if ps & PS_HOVER != 0 && !node.hover {
            return false;
        }
        if ps & (PS_FIRST | PS_ONLY) != 0 && (prev_elem(d, e) != 0 || parent_elem(d, e) == 0) {
            return false;
        }
        if ps & (PS_LAST | PS_ONLY) != 0 && (next_elem(d, e) != 0 || parent_elem(d, e) == 0) {
            return false;
        }
        if ps & PS_ROOT != 0 && (node.parent == 0 || d.n(node.parent).typ != N_DOC) {
            return false;
        }
        if ps & PS_EMPTY != 0 {
            let mut k = node.first;
            while k != 0 {
                let kn = d.n(k);
                if kn.typ == N_ELEM || (kn.typ == N_TEXT && !kn.text.is_empty()) {
                    return false;
                }
                k = kn.next;
            }
        }
        if ps & PS_LINK != 0 && (!(node.tag == "a" || node.tag == "area") || node.attr("href").is_none()) {
            return false;
        }
        if ps & (PS_FIRST_T | PS_ONLY_T) != 0 {
            let mut k = prev_elem(d, e);
            while k != 0 {
                if d.n(k).tag == node.tag {
                    return false;
                }
                k = prev_elem(d, k);
            }
        }
        if ps & (PS_LAST_T | PS_ONLY_T) != 0 {
            let mut k = next_elem(d, e);
            while k != 0 {
                if d.n(k).tag == node.tag {
                    return false;
                }
                k = next_elem(d, k);
            }
        }
        if ps & PS_CHECKED != 0 && !(node.checked || (node.tag == "option" && node.attr("selected").is_some())) {
            return false;
        }
        if ps & PS_DISABLED != 0 && node.attr("disabled").is_none() {
            return false;
        }
        if ps & PS_ENABLED != 0 && node.attr("disabled").is_some() {
            return false;
        }
    }
    if c.nth_kind != 0 {
        let mut idx = 1;
        match c.nth_kind {
            1 => {
                let mut k = prev_elem(d, e);
                while k != 0 {
                    idx += 1;
                    k = prev_elem(d, k);
                }
            }
            2 => {
                let mut k = next_elem(d, e);
                while k != 0 {
                    idx += 1;
                    k = next_elem(d, k);
                }
            }
            3 => {
                let mut k = prev_elem(d, e);
                while k != 0 {
                    if d.n(k).tag == node.tag {
                        idx += 1;
                    }
                    k = prev_elem(d, k);
                }
            }
            _ => {
                let mut k = next_elem(d, e);
                while k != 0 {
                    if d.n(k).tag == node.tag {
                        idx += 1;
                    }
                    k = next_elem(d, k);
                }
            }
        }
        if !nth_ok(c.nth_a, c.nth_b, idx) {
            return false;
        }
    }
    for n in &c.nots {
        if match_list(d, e, n) {
            return false;
        }
    }
    if let Some(is) = &c.is_ {
        if !match_list(d, e, is) {
            return false;
        }
    }
    true
}

pub fn match_sel(d: &Doc, e: NodeId, s: &Sel, idx: usize) -> bool {
    if !match_comp(d, e, &s.c[idx]) {
        return false;
    }
    if idx == 0 {
        return true;
    }
    match s.c[idx].comb {
        b'>' => {
            let p = parent_elem(d, e);
            p != 0 && match_sel(d, p, s, idx - 1)
        }
        b'+' => {
            let p = prev_elem(d, e);
            p != 0 && match_sel(d, p, s, idx - 1)
        }
        b'~' => {
            let mut p = prev_elem(d, e);
            while p != 0 {
                if match_sel(d, p, s, idx - 1) {
                    return true;
                }
                p = prev_elem(d, p);
            }
            false
        }
        _ => {
            let mut p = parent_elem(d, e);
            while p != 0 {
                if match_sel(d, p, s, idx - 1) {
                    return true;
                }
                p = parent_elem(d, p);
            }
            false
        }
    }
}

pub fn match_list(d: &Doc, e: NodeId, list: &SelList) -> bool {
    list.iter().any(|s| s.pe == 0 && match_sel(d, e, s, s.c.len() - 1))
}

/// element.matches(); -1 se o seletor e invalido.
pub fn css_match(d: &Doc, el: NodeId, selector: &str) -> i32 {
    let l = parse_selectors(selector);
    if l.is_empty() {
        return -1;
    }
    match_list(d, el, &l) as i32
}

/// querySelectorAll; None se o seletor e invalido.
pub fn css_query(d: &Doc, root: NodeId, selector: &str, max: usize) -> Option<Vec<NodeId>> {
    let l = parse_selectors(selector);
    if l.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    let mut e = d.n(root).first;
    while e != 0 && out.len() < max {
        if d.n(e).typ == N_ELEM && match_list(d, e, &l) {
            out.push(e);
        }
        e = d.next_in_tree(e, root);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::parse_html;
    #[test]
    fn matching() {
        let d = parse_html("<div id=a class='x y'><p>1</p><p class=z>2</p><span lang=pt-BR>3</span></div>", "http://x/");
        let q = |s: &str| css_query(&d, d.root, s, 100).map(|v| v.len());
        assert_eq!(q("div#a.x.y > p"), Some(2));
        assert_eq!(q("p:first-child"), Some(1));
        assert_eq!(q("p:nth-child(2n)"), Some(1));
        assert_eq!(q("p + .z"), Some(1));
        assert_eq!(q("p ~ span"), Some(1));
        assert_eq!(q("[lang|=pt]"), Some(1));
        assert_eq!(q("p:not(.z)"), Some(1));
        assert_eq!(q(":is(p, span)"), Some(3));
        assert_eq!(q("p::marker"), None);
        assert_eq!(q("*:hover"), Some(0));
    }
}
