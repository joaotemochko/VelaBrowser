//! Cascata: indice de regras por chave (#id .classe tag [atributo]), filtro
//! de ancestrais, compartilhamento de estilo entre irmaos, ::before/::after e
//! getComputedStyle.

use super::select::{match_sel, Comp, Sel, PS_NEVER, PS_ROOT};
use super::values::{apply_decl, apply_value, expand_vars, parse_color, set_family, set_font_size, Ctx};
use super::*;
use crate::dom::{Doc, Node, NodeId, NF_PSEUDO, N_DOC, N_ELEM, N_TEXT};
use crate::util::{atoi, hash_str, icontains, ieq};
use std::cell::RefCell;
use std::collections::HashMap;

const UA_CSS: &str = concat!(
    "html,address,blockquote,body,dd,div,dl,dt,fieldset,form,frame,frameset,h1,h2,h3,h4,h5,h6,noframes,",
    "ol,p,ul,center,dir,hr,menu,pre,header,footer,nav,section,article,aside,main,figure,figcaption,hgroup,",
    "details,summary,legend,search,listing,xmp,plaintext,optgroup,address,dialog[open]{display:block}",
    "li{display:list-item}",
    "head,script,style,title,meta,link,template,noscript,datalist,param,source,track,base,area,",
    "[hidden],input[type=hidden i],dialog,noembed,noframes,map,slot,option{display:none}",
    "dialog[open]{display:block;position:absolute;left:0;right:0;margin:auto;border:2px solid;padding:1em;background:white}",
    "table{display:table;border-spacing:2px;box-sizing:border-box}",
    "tr{display:table-row}thead,tbody,tfoot{display:table-row-group}",
    "td,th{display:table-cell;padding:1px;vertical-align:middle}th{font-weight:bold;text-align:center}",
    "caption{display:table-caption;text-align:center}col,colgroup{display:none}",
    "body{margin:8px}",
    "h1{font-size:2em;margin:.67em 0;font-weight:bold}",
    "h2{font-size:1.5em;margin:.83em 0;font-weight:bold}",
    "h3{font-size:1.17em;margin:1em 0;font-weight:bold}",
    "h4{margin:1.33em 0;font-weight:bold}",
    "h5{font-size:.83em;margin:1.67em 0;font-weight:bold}",
    "h6{font-size:.67em;margin:2.33em 0;font-weight:bold}",
    "p,dl,ul,ol,menu,dir{margin:1em 0}blockquote,figure{margin:1em 40px}",
    "ul,ol,menu,dir{padding-left:40px}ol{list-style-type:decimal}",
    "ul ul,ol ul{list-style-type:circle}ul ul ul,ol ul ul,ul ol ul{list-style-type:square}",
    "li ul,li ol,ul ul,ol ol,ul ol,ol ul{margin-top:0;margin-bottom:0}",
    "dd{margin-left:40px}",
    "b,strong{font-weight:bold}i,em,cite,var,dfn,address{font-style:italic}",
    "code,kbd,samp,tt,pre,listing,xmp,plaintext{font-family:monospace}",
    "pre,listing,xmp,plaintext{white-space:pre;margin:1em 0}",
    "a:link{color:#0000EE;text-decoration:underline;cursor:pointer}",
    "u,ins{text-decoration:underline}s,strike,del{text-decoration:line-through}",
    "small{font-size:smaller}big{font-size:larger}",
    "sub{vertical-align:sub;font-size:smaller}sup{vertical-align:super;font-size:smaller}",
    "hr{border:1px solid #c0c0c0;margin:.5em 0;height:0}",
    "center{text-align:-webkit-center}nobr{white-space:nowrap}",
    "mark{background:yellow;color:black}",
    "fieldset{margin:0 2px;padding:.35em .75em .625em;border:2px solid #c0c0c0}legend{padding:0 2px}",
    "details>:not(summary){display:none}details[open]>:not(summary){display:block}",
    "summary{display:block;cursor:pointer}",
    "img,svg,video,canvas,iframe,embed,object,audio{display:inline-block}",
    "iframe{border:2px solid #c0c0c0}",
    "input,select,textarea,button{display:inline-block;font-size:13px}",
    "input,textarea,select{border:1px solid #767676;padding:2px 3px;background:white;color:black}",
    "button,input[type=submit i],input[type=button i],input[type=reset i]{border:1px solid #767676;",
    "padding:2px 8px;background:#efefef;color:black;border-radius:3px;cursor:pointer;text-align:center}",
    "input[type=checkbox i],input[type=radio i]{border:1px solid #767676;padding:0;width:13px;height:13px;margin:3px}",
    "input[type=radio i]{border-radius:7px}",
    "input[type=image i]{border:0}",
    "textarea{white-space:pre-wrap}",
    "abbr[title]{text-decoration:underline}",
    "ruby>rt{display:none}"
);
/// modo quirks: tabelas nao herdam fonte nem alinhamento
const QUIRKS_CSS: &str =
    "table{text-align:left;font-size:medium;font-weight:normal;font-style:normal;white-space:normal;line-height:normal}img{vertical-align:bottom}";

thread_local! {
    static UA: Rc<Sheet> = Rc::new(parse_sheet(UA_CSS, 0));
    static QUIRKS: Rc<Sheet> = Rc::new(parse_sheet(QUIRKS_CSS, 0));
    static IDX: RefCell<Index> = RefCell::new(Index::default());
}

// ------------------------------------------------------------------- indice
#[derive(Default)]
struct Index {
    buckets: HashMap<String, Vec<Rc<Rule>>>,
    universal: Vec<Rc<Rule>>,
    rootrules: Vec<Rc<Rule>>,
    indexed: Vec<*const Sheet>,
    doc_uid: u64,
    gen: u32,
    quirks: bool,
    order: u32,
    valid: bool,
}

/// Pagina trocada (ou aba): o proximo indice e feito do zero.
pub fn forget_doc() {
    IDX.with(|i| i.borrow_mut().valid = false);
}

const BLOOM: usize = 4096;
#[inline]
fn feat_hash(kind: u8, s: &[u8]) -> u32 {
    (hash_str(s).wrapping_mul(31).wrapping_add(kind as u32)) & (BLOOM as u32 - 1)
}

/// Compostos a esquerda de um combinador de descendencia/filho: suas
/// caracteristicas precisam aparecer em algum ancestral.
pub(crate) fn rule_ancestors(s: &Sel) -> ([u32; 4], u8) {
    let mut anc = [0u32; 4];
    let mut n = 0usize;
    for i in (1..s.c.len()).rev() {
        let cmb = s.c[i].comb;
        if cmb == b'+' || cmb == b'~' {
            break; // irmaos: nao sao ancestrais
        }
        let c = &s.c[i - 1];
        if n < 4 {
            if let Some(id) = &c.id {
                anc[n] = feat_hash(b'#', id.as_bytes());
                n += 1;
            }
        }
        if n < 4 {
            if let Some(cl) = c.cls.first() {
                anc[n] = feat_hash(b'.', cl.as_bytes());
                n += 1;
            }
        }
        if n < 4 && c.id.is_none() && c.cls.is_empty() {
            if let Some(t) = c.tag {
                anc[n] = feat_hash(b't', t.as_bytes());
                n += 1;
            }
        }
    }
    (anc, n as u8)
}

fn comp_key(c: &Comp) -> String {
    if let Some(id) = &c.id {
        format!("#{}", id)
    } else if let Some(cl) = c.cls.first() {
        format!(".{}", cl)
    } else if let Some(t) = c.tag {
        t.to_string()
    } else if let Some(a) = c.at.first() {
        format!("[{}", a.name)
    } else {
        String::new()
    }
}

impl Index {
    fn index_rule(&mut self, r: &Rc<Rule>) {
        r.order.set(self.order);
        self.order += 1;
        r.multi.set(false);
        // :focus, :active, :visited...: nunca casam aqui, nem entram no indice
        if r.sel.c.iter().any(|c| c.ps & PS_NEVER != 0) {
            return;
        }
        let c = r.sel.c.last().unwrap();
        let key = comp_key(c);
        if !key.is_empty() {
            self.buckets.entry(key).or_default().push(r.clone());
            return;
        }
        if c.ps & PS_ROOT != 0 && c.is_.is_none() {
            self.rootrules.push(r.clone());
            return;
        }
        if let Some(is) = &c.is_ {
            // :is(.a, .b) / :where(...): a regra entra no balde de cada alternativa
            let keys: Vec<String> = is.iter().map(|alt| comp_key(alt.c.last().unwrap())).collect();
            if keys.iter().all(|k| !k.is_empty()) && keys.len() <= 16 {
                let mut seen: Vec<&String> = Vec::new();
                for k in &keys {
                    if seen.contains(&k) {
                        continue;
                    }
                    seen.push(k);
                    self.buckets.entry(k.clone()).or_default().push(r.clone());
                }
                r.multi.set(seen.len() > 1);
                return;
            }
        }
        self.universal.push(r.clone());
    }

    fn build(&mut self, d: &Doc) {
        if self.valid && self.gen == d.sheets_gen && self.doc_uid == d.uid && self.quirks == d.quirks {
            return;
        }
        let list: Vec<*const Sheet> = d.sheets.iter().map(Rc::as_ptr).collect();
        let mut incr = self.valid && self.doc_uid == d.uid && self.quirks == d.quirks;
        if incr {
            // as folhas antigas, na mesma ordem relativa?
            let mut j = 0;
            for p in &list {
                if j < self.indexed.len() && *p == self.indexed[j] {
                    j += 1;
                }
            }
            incr = j == self.indexed.len();
        }
        let ua = UA.with(|s| s.clone());
        let qk = QUIRKS.with(|s| s.clone());
        if incr {
            for sh in &d.sheets {
                if !self.indexed.contains(&Rc::as_ptr(sh)) {
                    for r in &sh.rules {
                        self.index_rule(r);
                    }
                }
            }
            // ordem do documento: renumera tudo (barato: sem hash)
            let mut o = 0;
            for r in &ua.rules {
                r.order.set(o);
                o += 1;
            }
            if d.quirks {
                for r in &qk.rules {
                    r.order.set(o);
                    o += 1;
                }
            }
            for sh in &d.sheets {
                for r in &sh.rules {
                    r.order.set(o);
                    o += 1;
                }
            }
            self.order = o;
        } else {
            self.buckets.clear();
            self.universal.clear();
            self.rootrules.clear();
            self.order = 0;
            for r in &ua.rules {
                self.index_rule(r);
            }
            if d.quirks {
                for r in &qk.rules {
                    self.index_rule(r);
                }
            }
            for sh in &d.sheets {
                for r in &sh.rules {
                    self.index_rule(r);
                }
            }
        }
        self.indexed = list;
        self.gen = d.sheets_gen;
        self.doc_uid = d.uid;
        self.quirks = d.quirks;
        self.valid = true;
    }
}

// ------------------------------------------------------------------ cascata
struct Share {
    h: u32,
    parent: *const Style,
    tag: &'static str,
    rules: Vec<*const Rule>,
    nr: usize,
    st: Rc<Style>,
    ps: [Option<Rc<Style>>; 2],
}

struct SCtx<'d> {
    d: &'d Doc,
    matched: Vec<Rc<Rule>>,
    pm: Vec<Rc<Rule>>,
    bloom: Vec<u16>,
    share: Vec<Option<Share>>,
    out: Vec<Option<Rc<Style>>>,
    pseudo: Vec<(NodeId, u8, Rc<Style>)>,
}

const NSHARE: usize = 2048;

fn bloom_node(x: &mut SCtx, e: NodeId, add: bool) {
    let n = x.d.n(e);
    let mut bump = |h: u32| {
        let v = &mut x.bloom[h as usize];
        *v = if add { v.wrapping_add(1) } else { v.wrapping_sub(1) };
    };
    if !n.tag.is_empty() {
        bump(feat_hash(b't', n.tag.as_bytes()));
    }
    if let Some(id) = n.attr("id") {
        if !id.is_empty() {
            bump(feat_hash(b'#', id.as_bytes()));
        }
    }
    if let Some(cl) = n.attr("class") {
        for t in cl.split(|c: char| c.is_ascii() && is_ws(c as u8)) {
            if !t.is_empty() {
                bump(feat_hash(b'.', t.as_bytes()));
            }
        }
    }
}

fn try_rules(x: &mut SCtx, e: NodeId, rs: &[Rc<Rule>]) {
    'next: for r in rs {
        for k in 0..r.nanc as usize {
            if x.bloom[r.anc[k] as usize] == 0 {
                continue 'next;
            }
        }
        if r.media.as_ref().is_some_and(|m| !m.ok()) {
            continue;
        }
        if match_sel(x.d, e, &r.sel, r.sel.c.len() - 1) {
            if r.b.decls().is_empty() {
                continue;
            }
            let arr = if r.sel.pe != 0 { &mut x.pm } else { &mut x.matched };
            if r.multi.get() && arr.iter().rev().any(|q| Rc::ptr_eq(q, r)) {
                continue;
            }
            arr.push(r.clone());
        }
    }
}

fn rule_cmp(x: &Rc<Rule>, y: &Rc<Rule>) -> std::cmp::Ordering {
    x.origin.cmp(&y.origin).then(x.spec.cmp(&y.spec)).then(x.order.get().cmp(&y.order.get()))
}

/// O escopo do pai e compartilhado: o elemento ganha um escopo proprio na
/// primeira propriedade --custom que definir.
fn set_var(st: &mut Style, parent: &Style, name: &Str, val: &Str) {
    let shared = match (&st.vars, &parent.vars) {
        (None, _) => true,
        (Some(a), Some(b)) => Rc::ptr_eq(a, b),
        _ => false,
    };
    if shared {
        st.vars = Some(Rc::new(VarScope { parent: st.vars.take(), tab: HashMap::new() }));
    }
    // "--x: var(--x, 1rem)": ciclo -> a propriedade fica invalida
    let mut v = Some(val.clone());
    let mut p = 0;
    while let Some(k) = val[p..].find("var(") {
        let q = val[p + k + 4..].trim_start();
        if let Some(rest) = q.strip_prefix(&**name) {
            if rest.is_empty() || rest.starts_with(',') || rest.starts_with(')') || rest.starts_with(' ') {
                v = None;
                break;
            }
        }
        p += k + 4;
    }
    let sc = st.vars.as_mut().unwrap();
    match Rc::get_mut(sc) {
        Some(s) => {
            s.tab.insert(name.clone(), v);
        }
        None => {
            // escopo ja compartilhado (nao deveria): copia
            let mut s = VarScope { parent: sc.parent.clone(), tab: sc.tab.clone() };
            s.tab.insert(name.clone(), v);
            *sc = Rc::new(s);
        }
    }
}

fn px_or_pct(v: &str) -> String {
    if v.ends_with('%') {
        v.to_string()
    } else {
        format!("{}px", atoi(v))
    }
}

/// Dicas de apresentacao (atributos HTML antigos).
fn presentational(c: &mut Ctx, e: NodeId, font_size: bool) {
    let d = c.doc;
    let n = d.n(e);
    let tag = n.tag;
    if tag == "font" && font_size {
        if let Some(v) = n.attr("size") {
            const SZ: [i32; 8] = [10, 10, 13, 16, 18, 24, 32, 48];
            let mut s = atoi(v);
            if let Some(r) = v.strip_prefix('+') {
                s = 3 + atoi(r);
            } else if let Some(r) = v.strip_prefix('-') {
                s = 3 - atoi(r);
            }
            c.st.font_size = SZ[s.clamp(1, 7) as usize];
        }
        return;
    }
    if let Some(v) = n.attr("bgcolor") {
        apply_decl(c, P::BACKGROUND_COLOR, v);
    }
    if tag == "body" {
        if let Some(v) = n.attr("text") {
            apply_decl(c, P::COLOR, v);
        }
    }
    let noimg = tag != "img" && tag != "canvas" && tag != "svg";
    if let Some(v) = n.attr("width").filter(|v| !v.is_empty()) {
        if noimg {
            apply_decl(c, P::WIDTH, &px_or_pct(v));
        }
    }
    if let Some(v) = n.attr("height").filter(|v| !v.is_empty()) {
        if noimg {
            apply_decl(c, P::HEIGHT, &px_or_pct(v));
        }
    }
    if let Some(v) = n.attr("align") {
        if tag == "table" || tag == "img" {
            if ieq(v, "center") {
                c.st.margin[1].kind = L_AUTO;
                c.st.margin[3].kind = L_AUTO;
            } else if ieq(v, "left") {
                c.st.floating = 1;
            } else if ieq(v, "right") {
                c.st.floating = 2;
            }
        } else if ieq(v, "center") || ieq(v, "middle") {
            // como no Chrome: align=center vira -webkit-center (centraliza tabelas filhas)
            apply_decl(c, P::TEXT_ALIGN, "-webkit-center");
        } else {
            apply_decl(c, P::TEXT_ALIGN, v);
        }
    }
    if let Some(v) = n.attr("valign") {
        apply_decl(c, P::VERTICAL_ALIGN, v);
    }
    if tag == "font" {
        if let Some(v) = n.attr("color") {
            apply_decl(c, P::COLOR, v);
        }
        if let Some(v) = n.attr("face") {
            set_family(c.st, v);
        }
    }
    if tag == "table" {
        if let Some(v) = n.attr("border") {
            if atoi(v) > 0 {
                apply_decl(c, P::BORDER, &format!("{}px solid #808080", atoi(v)));
            }
        }
        if let Some(v) = n.attr("cellspacing") {
            c.st.gap_col = Len::px(atoi(v));
        }
    }
    if tag == "td" || tag == "th" {
        let mut t = n.parent;
        while t != 0 && !d.is(t, "table") {
            t = d.n(t).parent;
        }
        if t != 0 {
            if let Some(v) = d.attr(t, "cellpadding") {
                c.st.padding = [Len::px(atoi(v)); 4];
            }
            if let Some(v) = d.attr(t, "border") {
                if atoi(v) > 0 {
                    c.st.border_w = [1; 4];
                    c.st.border_c = [0xFF808080; 4];
                }
            }
        }
        if n.attr("nowrap").is_some() {
            c.st.white_space = WS_NOWRAP;
        }
    }
    if tag == "img" {
        if let Some(v) = n.attr("border") {
            c.st.border_w = [atoi(v); 4];
            c.st.border_c = [CUR_COLOR; 4];
        }
        if let Some(v) = n.attr("hspace") {
            c.st.margin[1] = Len::px(atoi(v));
            c.st.margin[3] = Len::px(atoi(v));
        }
        if let Some(v) = n.attr("vspace") {
            c.st.margin[0] = Len::px(atoi(v));
            c.st.margin[2] = Len::px(atoi(v));
        }
    }
    if tag == "hr" {
        if let Some(v) = n.attr("size") {
            c.st.border_w[0] = (atoi(v) - 1).max(1);
        }
        if let Some(v) = n.attr("color") {
            if let Some(col) = parse_color(v) {
                c.st.border_c = [col; 4];
                c.st.bg = col;
            }
        }
        if let Some(v) = n.attr("width") {
            apply_decl(c, P::WIDTH, &px_or_pct(v));
            c.st.margin[1].kind = L_AUTO;
            c.st.margin[3].kind = L_AUTO;
        }
    }
    if tag == "ul" || tag == "ol" || tag == "li" {
        if let Some(v) = n.attr("type") {
            if v == "1" {
                c.st.list_style = LS_DECIMAL;
            } else if ieq(v, "a") {
                c.st.list_style = LS_ALPHA;
            } else if ieq(v, "i") {
                c.st.list_style = LS_ROMAN;
            } else {
                apply_decl(c, P::LIST_STYLE_TYPE, v);
            }
        }
    }
}

fn new_style(parent: Option<&Style>) -> Style {
    let mut st = Style::initial();
    if let Some(p) = parent {
        st.color = p.color;
        st.font_size = p.font_size;
        st.bold = p.bold;
        st.weight = p.weight;
        st.italic = p.italic;
        st.mono = p.mono;
        st.fam = p.fam;
        st.ffb = p.ffb;
        st.text_align = p.text_align;
        st.wk_center = p.wk_center;
        st.white_space = p.white_space;
        st.list_style = p.list_style;
        st.line_height = p.line_height;
        st.visibility = p.visibility;
        st.upper = p.upper;
        st.lower = p.lower;
        st.capitalize = p.capitalize;
        st.cursor_pointer = p.cursor_pointer;
        st.vars = p.vars.clone();
        st.underline = p.underline;
        st.strike = p.strike;
        st.letter_spacing = p.letter_spacing;
        st.indent = p.indent;
        st.break_words = p.break_words;
    }
    st
}

/// Aplica as regras M (ja em ordem) e o estilo inline sobre st.
#[allow(clippy::too_many_arguments)]
fn cascade(d: &Doc, e: NodeId, st: &mut Style, parent: &Style, root_fs: i32, m: &[Rc<Rule>], idecl: &[Decl], pseudo: u8) {
    let base_of = |r: &Rule| r.b.meta.base.borrow().clone();
    // 1) propriedades --custom (normais, depois !important)
    for imp in [false, true] {
        for r in m {
            for dc in r.b.decls() {
                if dc.prop == P::CUSTOM && dc.important == imp {
                    set_var(st, parent, dc.name.as_ref().unwrap(), &dc.val);
                }
            }
        }
        for dc in idecl {
            if dc.prop == P::CUSTOM && dc.important == imp {
                set_var(st, parent, dc.name.as_ref().unwrap(), &dc.val);
            }
        }
    }
    // 2) font-size primeiro: em/ex das outras propriedades dependem dele
    let mut fs: Option<(&Decl, Option<String>)> = None;
    for imp in [false, true] {
        for r in m {
            for dc in r.b.decls() {
                if (dc.prop == P::FONT_SIZE || dc.prop == P::FONT) && dc.important == imp {
                    fs = Some((dc, base_of(r)));
                }
            }
        }
        for dc in idecl {
            if (dc.prop == P::FONT_SIZE || dc.prop == P::FONT) && dc.important == imp {
                fs = Some((dc, None));
            }
        }
    }
    let mut c = Ctx { st, parent, doc: d, el: e, root_fs, base: None };
    if pseudo == 0 && d.is(e, "font") && d.attr(e, "size").is_some() {
        presentational(&mut c, e, true);
    }
    if let Some((dc, base)) = fs {
        c.base = base;
        if dc.prop == P::FONT_SIZE {
            let v = &dc.val;
            if icontains(v, "var(") {
                let mut b = String::new();
                if expand_vars(c.st, v, &mut b, 0) {
                    set_font_size(&mut c, &b);
                }
            } else {
                set_font_size(&mut c, v);
            }
        } else {
            apply_value(&mut c, P::FONT, &dc.val);
        }
    }
    if pseudo == 0 && d.n(e).parent != 0 && d.typ(d.n(e).parent) == N_DOC {
        c.root_fs = c.st.font_size;
    }
    // 3) o resto, por precedencia
    let ua_end = m.iter().take_while(|r| r.origin == 0).count();
    for r in &m[..ua_end] {
        c.base = base_of(r);
        for dc in r.b.decls() {
            if !dc.important && dc.prop != P::CUSTOM && dc.prop != P::FONT_SIZE {
                apply_value(&mut c, dc.prop, &dc.val);
            }
        }
    }
    c.base = None;
    if pseudo == 0 {
        presentational(&mut c, e, false);
    }
    for r in &m[ua_end..] {
        c.base = base_of(r);
        for dc in r.b.decls() {
            if !dc.important && dc.prop != P::CUSTOM && dc.prop != P::FONT_SIZE && dc.prop != P::FONT {
                apply_value(&mut c, dc.prop, &dc.val);
            }
        }
    }
    c.base = None;
    for dc in idecl {
        if !dc.important && dc.prop != P::CUSTOM && dc.prop != P::FONT_SIZE && dc.prop != P::FONT {
            apply_value(&mut c, dc.prop, &dc.val);
        }
    }
    for r in m {
        c.base = base_of(r);
        for dc in r.b.decls() {
            if dc.important && dc.prop != P::CUSTOM && dc.prop != P::FONT_SIZE && dc.prop != P::FONT {
                apply_value(&mut c, dc.prop, &dc.val);
            }
        }
    }
    c.base = None;
    for dc in idecl {
        if dc.important && dc.prop != P::CUSTOM && dc.prop != P::FONT_SIZE && dc.prop != P::FONT {
            apply_value(&mut c, dc.prop, &dc.val);
        }
    }

    // acertos finais
    let st = c.st;
    for s in 0..4 {
        if st.border_c[s] == CUR_COLOR {
            st.border_c[s] = st.color;
        }
    }
    let blockify = |st: &mut Style| {
        st.display = match st.display {
            D_INLINE | D_INLINE_BLOCK => D_BLOCK,
            D_INLINE_FLEX => D_FLEX,
            D_INLINE_GRID => D_GRID,
            D_INLINE_TABLE => D_TABLE,
            x => x,
        }
    };
    // -webkit-box vertical (o par de -webkit-line-clamp): o Chrome faz layout de bloco
    if st.flow_root & 12 == 12 {
        st.display = if st.display == D_INLINE_FLEX { D_INLINE_BLOCK } else { D_BLOCK };
        st.flow_root |= 1;
    } else {
        st.line_clamp = 0;
    }
    if st.position == POS_ABSOLUTE || st.position == POS_FIXED || st.floating != 0 {
        blockify(st);
    }
    if matches!(parent.display, D_FLEX | D_INLINE_FLEX | D_GRID | D_INLINE_GRID) && pseudo == 0
        || (pseudo != 0 && matches!(parent.display, D_FLEX | D_INLINE_FLEX | D_GRID | D_INLINE_GRID))
    {
        blockify(st);
    }
    if pseudo == 0 && d.n(e).parent != 0 && d.typ(d.n(e).parent) == N_DOC && st.display == D_INLINE {
        st.display = D_BLOCK;
    }
    if st.position == POS_ABSOLUTE && st.overflow_hidden {
        let w = if st.width.kind == L_VAL && st.width.pct == 0 { st.width.px } else { 100 };
        let h = if st.height.kind == L_VAL && st.height.pct == 0 { st.height.px } else { 100 };
        if w <= 1 && h <= 1 {
            st.hidden_clip = true;
        }
    }
    if (st.position == POS_ABSOLUTE || st.position == POS_FIXED)
        && ((st.inset[3].kind == L_VAL && st.inset[3].px < -1000) || (st.inset[0].kind == L_VAL && st.inset[0].px < -1000))
    {
        st.hidden_clip = true; // "skip links" fora da tela: left:-9999px
    }
    if st.font_size < 1 {
        st.font_size = 1;
    }
}

/// O estilo pode vir do cache de compartilhamento?
fn can_share(n: &Node) -> bool {
    const TAGS: &[&str] = &[
        "td", "th", "table", "font", "body", "img", "canvas", "svg", "hr", "html", "input", "select", "textarea", "iframe", "video",
        "embed", "object",
    ];
    if TAGS.contains(&n.tag) {
        return false;
    }
    const ATTRS: &[&str] = &[
        "align",
        "bgcolor",
        "border",
        "cellspacing",
        "cellpadding",
        "color",
        "face",
        "height",
        "hspace",
        "nowrap",
        "size",
        "text",
        "valign",
        "vspace",
        "width",
        "type",
        "dir",
        "hidden",
        "start",
        "value",
    ];
    !n.attrs.iter().any(|a| ATTRS.contains(&a.name))
}

fn style_pseudos(x: &mut SCtx, e: NodeId, st: &Rc<Style>, root_fs: i32) -> [Option<Rc<Style>>; 2] {
    let mut out = [None, None];
    for pe in 1..=2u8 {
        let tmp: Vec<Rc<Rule>> = x.pm.iter().filter(|r| r.sel.pe == pe).cloned().collect();
        if tmp.is_empty() {
            continue;
        }
        let mut ps = new_style(Some(st));
        cascade(x.d, e, &mut ps, st, root_fs, &tmp, &[], pe);
        if ps.content.is_none() || ps.display == D_NONE {
            continue;
        }
        let ps = Rc::new(ps);
        x.pseudo.push((e, pe, ps.clone()));
        out[pe as usize - 1] = Some(ps);
    }
    out
}

fn ptr<T>(r: &Rc<T>) -> usize {
    Rc::as_ptr(r) as *const u8 as usize
}

/// Calcula o estilo de um elemento (o pai ja tem o seu) e o dos seus ::before/::after.
fn style_element(x: &mut SCtx, idx: &Index, e: NodeId, parent: &Rc<Style>, root_fs: i32) -> Rc<Style> {
    x.matched.clear();
    x.pm.clear();
    let d = x.d;
    let node = d.n(e);
    if let Some(id) = node.attr("id").filter(|s| !s.is_empty()) {
        if let Some(b) = idx.buckets.get(&format!("#{}", id)) {
            try_rules(x, e, b);
        }
    }
    if let Some(cls) = node.attr("class") {
        let mut seen: Vec<&str> = Vec::new();
        let mut key = String::with_capacity(32);
        for t in cls.split(|c: char| c.is_ascii() && is_ws(c as u8)) {
            if t.is_empty() || t.len() > 290 || seen.contains(&t) {
                continue;
            }
            seen.push(t);
            key.clear();
            key.push('.');
            key.push_str(t);
            if let Some(b) = idx.buckets.get(&key) {
                try_rules(x, e, b);
            }
        }
    }
    if let Some(b) = idx.buckets.get(node.tag) {
        try_rules(x, e, b);
    }
    for a in &node.attrs {
        if let Some(b) = idx.buckets.get(&format!("[{}", a.name)) {
            try_rules(x, e, b);
        }
    }
    try_rules(x, e, &idx.universal);
    if node.parent != 0 && d.typ(node.parent) == N_DOC {
        try_rules(x, e, &idx.rootrules);
    }
    if x.matched.len() > 1 {
        x.matched.sort_by(rule_cmp);
    }
    if x.pm.len() > 1 {
        x.pm.sort_by(rule_cmp);
    }
    let inl = node.attr("style").filter(|s| !s.is_empty());
    let attr_content = x.pm.iter().any(|r| r.b.uses_attr.get());
    let mut slot = None;
    let mut h: u32 = 0;
    if !attr_content && inl.is_none() && can_share(node) {
        h = (ptr(parent) as u32).wrapping_mul(2654435761) ^ hash_str(node.tag.as_bytes());
        for r in &x.matched {
            h = h.wrapping_mul(31).wrapping_add((ptr(r) >> 4) as u32);
        }
        for r in &x.pm {
            h = h.wrapping_mul(37).wrapping_add((ptr(r) >> 4) as u32);
        }
        let si = (h as usize) & (NSHARE - 1);
        if let Some(sh) = &x.share[si] {
            if sh.h == h
                && sh.parent == Rc::as_ptr(parent)
                && sh.tag == node.tag
                && sh.nr == x.matched.len()
                && sh.rules.len() == x.matched.len() + x.pm.len()
                && sh.rules.iter().zip(x.matched.iter().chain(x.pm.iter())).all(|(a, b)| *a == Rc::as_ptr(b))
            {
                let st = sh.st.clone();
                let ps = sh.ps.clone();
                for (k, p) in ps.into_iter().enumerate() {
                    if let Some(p) = p {
                        x.pseudo.push((e, k as u8 + 1, p));
                    }
                }
                return st;
            }
        }
        slot = Some(si);
    }
    let idecl = inl.map(parse_decls).unwrap_or_default();
    let mut st = new_style(Some(parent));
    let matched = std::mem::take(&mut x.matched);
    cascade(d, e, &mut st, parent, root_fs, &matched, &idecl, 0);
    let st = Rc::new(st);
    let mut pst = [None, None];
    if !x.pm.is_empty() && st.display != D_NONE {
        pst = style_pseudos(x, e, &st, root_fs);
    }
    if let Some(si) = slot {
        let rules: Vec<*const Rule> = matched.iter().chain(x.pm.iter()).map(Rc::as_ptr).collect();
        x.share[si] = Some(Share { h, parent: Rc::as_ptr(parent), tag: node.tag, nr: matched.len(), rules, st: st.clone(), ps: pst });
    }
    x.matched = matched;
    st
}

fn style_tree(x: &mut SCtx, idx: &Index, n: NodeId, parent: &Rc<Style>, root_fs: i32) {
    let d = x.d;
    let mut k = d.n(n).first;
    while k != 0 {
        if d.typ(k) == N_ELEM {
            let st = style_element(x, idx, k, parent, root_fs);
            let rfs = if d.typ(n) == N_DOC { st.font_size } else { root_fs };
            if st.display != D_NONE {
                x.out[k as usize - 1] = Some(st.clone());
                if d.n(k).first != 0 {
                    bloom_node(x, k, true);
                    style_tree(x, idx, k, &st, rfs);
                    bloom_node(x, k, false);
                }
            }
        }
        k = d.n(k).next;
    }
}

/// Cascata em toda a arvore; os estilos (e os ::before/::after) vao para os nodos.
pub fn style_doc(d: &mut Doc, vw: i32, vh: i32) {
    set_viewport(vw, vh);
    for sh in d.sheets.clone() {
        if !sh.faces_done.get() {
            register_faces(&sh, &d.url);
        }
    }
    let (out, pseudo) = IDX.with(|ix| {
        let mut ix = ix.borrow_mut();
        ix.build(d);
        let mut x = SCtx {
            d,
            matched: Vec::with_capacity(64),
            pm: Vec::new(),
            bloom: vec![0u16; BLOOM],
            share: (0..NSHARE).map(|_| None).collect(),
            out: vec![None; d.nodes.len()],
            pseudo: Vec::new(),
        };
        // o nodo documento herda do estilo inicial
        let ini = initial_style();
        style_tree(&mut x, &ix, d.root, &ini, 16);
        (x.out, x.pseudo)
    });
    for (i, st) in out.into_iter().enumerate() {
        let n = &mut d.nodes[i];
        n.cs = st;
        n.pse = [0, 0];
    }
    d.clear_pseudo();
    for (e, pe, ps) in pseudo {
        let text = ps.content.clone().unwrap_or_else(|| Rc::from(""));
        let p = d.new_pseudo(Node {
            typ: N_ELEM,
            tag: if pe == 1 { "::before" } else { "::after" },
            flags: NF_PSEUDO,
            parent: e,
            cs: Some(ps),
            ..Default::default()
        });
        if !text.is_empty() {
            let t = d.new_pseudo(Node { typ: N_TEXT, parent: p, text: text.to_string(), ..Default::default() });
            let pn = d.nm(p);
            pn.first = t;
            pn.last = t;
        }
        d.nm(e).pse[pe as usize - 1] = p;
    }
}

// ------------------------------------------------- getComputedStyle (subconjunto)
fn put_color(out: &mut String, c: u32) {
    let a = c >> 24;
    if a == 255 {
        out.push_str(&format!("rgb({}, {}, {})", (c >> 16) & 255, (c >> 8) & 255, c & 255));
    } else {
        out.push_str(&format!("rgba({}, {}, {}, {}.{:02})", (c >> 16) & 255, (c >> 8) & 255, c & 255, a / 255, a * 100 / 255 % 100));
    }
}

pub fn computed(d: &Doc, n: NodeId, prop: &str) -> String {
    let mut out = String::new();
    let node = d.get(n);
    let s = node.and_then(|x| x.cs.as_ref());
    const DISP: [&str; 16] = [
        "none",
        "inline",
        "block",
        "inline-block",
        "list-item",
        "flex",
        "inline-flex",
        "grid",
        "inline-grid",
        "table",
        "inline-table",
        "table-row-group",
        "table-row",
        "table-cell",
        "table-caption",
        "contents",
    ];
    if prop == "display" {
        out.push_str(s.map(|s| DISP[s.display as usize & 15]).unwrap_or("none"));
        return out;
    }
    let (s, node) = match (s, node) {
        (Some(s), Some(n)) => (s, n),
        _ => return out,
    };
    match prop {
        "color" => put_color(&mut out, s.color),
        "background-color" => put_color(&mut out, s.bg),
        "font-size" => out.push_str(&format!("{}px", s.font_size)),
        "font-weight" => out.push_str(&format!("{}", if s.weight != 0 { s.weight } else { 400 })),
        "font-style" => out.push_str(if s.italic { "italic" } else { "normal" }),
        "visibility" => out.push_str(if s.visibility { "visible" } else { "hidden" }),
        "position" => out.push_str(["static", "relative", "absolute", "fixed", "sticky"][s.position as usize % 5]),
        "width" => out.push_str(&format!("{}px", node.bw)),
        "height" => out.push_str(&format!("{}px", node.bh)),
        "opacity" => out.push_str(if s.opacity >= 255 { "1" } else { "0" }),
        "text-align" => out.push_str(["left", "right", "center", "justify"][s.text_align as usize % 4]),
        "overflow" => out.push_str(if s.overflow_hidden { "hidden" } else { "visible" }),
        "line-height" => out.push_str(&format!("{}px", if s.line_height > 0 { s.line_height } else { s.font_size * 6 / 5 })),
        "font-family" => out.push_str(match s.ffb {
            FAM_MONO => "monospace",
            FAM_SANS | FAM_ARIAL => "sans-serif",
            _ => "serif",
        }),
        _ if prop.starts_with("--") => {
            if let Some(v) = s.var(prop) {
                out.push_str(&v);
            }
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::parse_html;
    #[test]
    fn cascade_basics() {
        let mut d = parse_html(
            "<!doctype html><style>:root{--c:#00f} p{color:red} .x{color:var(--c)} #y{color:green!important} p::before{content:'>'}</style><p>a</p><p class=x id=y style='color:black'>b</p><p class=x>c</p>",
            "http://x/",
        );
        let st = d.find(d.root, "style");
        let src = d.text_of(st);
        d.sheets.push(Rc::new(parse_sheet(&src, 1)));
        d.sheets_gen += 1;
        style_doc(&mut d, 800, 600);
        let ps: Vec<NodeId> = {
            let body = d.body();
            d.children(body).filter(|&c| d.is(c, "p")).collect()
        };
        let col = |id| d.n(id).cs.as_ref().unwrap().color;
        assert_eq!(col(ps[0]), 0xFFFF0000);
        assert_eq!(col(ps[1]), 0xFF008000);
        assert_eq!(col(ps[2]), 0xFF0000FF);
        assert!(d.n(ps[0]).pse[0] != 0);
        let head = d.head();
        assert!(d.n(head).cs.is_none());
        assert_eq!(d.n(d.body()).cs.as_ref().unwrap().margin[0].px, 8);
        assert_eq!(computed(&d, ps[0], "color"), "rgb(255, 0, 0)");
    }
}
