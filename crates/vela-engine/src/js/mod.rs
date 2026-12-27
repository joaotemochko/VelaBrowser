//! JavaScript das paginas com o QuickJS (porte de js.c).
//!
//! O DOM e exposto ao JS por um objeto `__vela` com funcoes nativas que
//! falam em ids de nodos (inteiros). O resto da API do navegador (Node,
//! Element, document, window, eventos, timers, fetch, URL...) e escrito em
//! JS no prelude.js, por cima dessas funcoes. Cada aba tem o seu runtime
//! ([`Js`]); ao navegar, o anterior e destruido inteiro.
//!
//! As nativas nunca seguram o DOM emprestado enquanto chamam o navegador
//! ([`Host`]) ou o proprio JS.

#![cfg_attr(vela_nojs, allow(dead_code, unused_imports))]

#[cfg(not(vela_nojs))]
mod sys;

use crate::dom::{Doc, NodeId, NONE};
use crate::net::{Fetch, ResourceType, Resp};
use std::cell::RefCell;
use std::rc::Rc;

/// O motor foi compilado com o QuickJS? (no MSVC nao: falta C11 atomico)
pub const AVAILABLE: bool = cfg!(not(vela_nojs));

/// O que o JS pede ao navegador (implementado pela aplicacao).
pub trait Host {
    /// URL da pagina exibida.
    fn url(&self) -> String;
    /// history.pushState / replaceState
    fn set_url(&self, url: &str);
    /// Navegar (URL absoluta) ou "vela:back".
    fn navigate(&self, url: &str);
    /// window.open, target=_blank
    fn open_tab(&self, url: &str);
    /// alert(), erros: aparece num balao na janela
    fn status(&self, msg: &str);
    fn title_changed(&self);
    /// (largura, altura, rolagem)
    fn viewport(&self) -> (i32, i32, i32);
    fn scroll_to(&self, y: i32);
    /// elemento no ponto (coordenadas da vista)
    fn hit(&self, x: i32, y: i32) -> NodeId;
    fn submit(&self, form: NodeId);
    /// document.cookie (o nucleo nunca entrega HttpOnly ao JS)
    fn cookie(&self, url: &str) -> String;
    fn set_cookie(&self, url: &str, v: &str);
    /// fetch/XHR sincrono (o prelude o embrulha em promessas)
    fn fetch(&self, f: &Fetch) -> Resp {
        crate::net::fetch_blocking(f)
    }
    /// mensagens do console
    fn log(&self, level: i32, msg: &str) {
        let pre = match level {
            2.. => "erro: ",
            1 => "aviso: ",
            _ => "",
        };
        println!("[vela/js] {pre}{msg}");
    }
}

/// prelude.js com a camada de compatibilidade dentro do mesmo IIFE
pub fn prelude() -> String {
    const P: &str = include_str!("prelude.js");
    const C: &str = include_str!("prelude_compat.js");
    let s = match P.rfind("})();") {
        Some(cut) => format!("{}\n{}\n{}", &P[..cut], C, &P[cut..]),
        None => format!("{P}\n{C}"),
    };
    // o mesmo User-Agent do HTTP (sem aspas/barras: literal JS seguro)
    let q = |v: &str| format!("'{}'", v.replace(['\\', '\''], ""));
    s.replace("__VELA_UA__", &q(&vela_net::default_user_agent())).replace("__VELA_PLATFORM__", &q(vela_net::ua_platform()))
}

/// prazo de um script inteiro (parse + execucao)
const SCRIPT_MS: u64 = 8000;
/// prazo de timer/evento: a janela fica no maximo isso sem responder
const EVENT_MS: u64 = 1000;
/// fatias estouradas seguidas ate parar os timers da pagina
const MAX_STRIKES: u32 = 4;

/// Estado compartilhado com as nativas (o contexto do QuickJS aponta para ele).
struct Shared {
    doc: Rc<RefCell<Doc>>,
    host: Rc<dyn Host>,
    deadline: std::cell::Cell<u64>,
    cur_script: std::cell::Cell<NodeId>,
    write_after: std::cell::Cell<NodeId>,
    loading: std::cell::Cell<bool>,
    script_q: RefCell<std::collections::VecDeque<NodeId>>,
    imap: RefCell<Vec<(String, String)>>,
    status: RefCell<String>,
    /// fatias de JS seguidas que estouraram o prazo (pagina presa em loop)
    strikes: std::cell::Cell<u32>,
}

fn connected(d: &Doc, mut n: NodeId) -> bool {
    while n != NONE {
        if d.n(n).typ == crate::dom::N_DOC {
            return true;
        }
        n = d.n(n).parent;
    }
    false
}

/// um <script> entrou no documento pelo JS: entra na fila para executar
fn check_scripts(sh: &Shared, d: &mut Doc, root: NodeId) {
    let mut n = root;
    while n != NONE {
        if d.is(n, "script") && d.n(n).flags & crate::dom::NF_SCRIPT_DONE == 0 {
            d.nm(n).flags |= crate::dom::NF_SCRIPT_DONE;
            sh.script_q.borrow_mut().push_back(n);
        }
        n = d.next_in_tree(n, root);
    }
}
fn mark_scripts_done(d: &mut Doc, root: NodeId) {
    let mut x = root;
    while x != NONE {
        if d.is(x, "script") {
            d.nm(x).flags |= crate::dom::NF_SCRIPT_DONE;
        }
        x = d.next_in_tree(x, root);
    }
}

#[cfg(not(vela_nojs))]
pub use imp::Js;
#[cfg(vela_nojs)]
pub use nojs::Js;

#[cfg(vela_nojs)]
mod nojs {
    use super::*;
    /// Motor compilado sem QuickJS: nada roda.
    pub struct Js;
    impl Js {
        pub fn new(_doc: Rc<RefCell<Doc>>, _host: Rc<dyn Host>) -> Option<Js> {
            None
        }
        pub fn run_script(&self, _src: &str, _name: &str, _script: NodeId) {}
        pub fn run_module(&self, _src: &str, _name: &str, _script: NodeId) {}
        pub fn set_importmap(&self, _json: &str) {}
        pub fn fire_loaded(&self) {}
        pub fn dispatch(&self, _t: NodeId, _ty: &str, _x: i32, _y: i32) -> bool {
            false
        }
        pub fn fire(&self, _t: NodeId, _ty: &str) {}
        pub fn key(&self, _t: NodeId, _k: &str, _code: i32) -> bool {
            false
        }
        pub fn tick(&self, _now: u64) -> i32 {
            -1
        }
        pub fn eval_url(&self, _code: &str) {}
        pub fn eval(&self, _code: &str) -> Option<String> {
            None
        }
        pub fn next_script(&self) -> NodeId {
            NONE
        }
        pub fn status(&self) -> String {
            String::new()
        }
    }
}

#[cfg(not(vela_nojs))]
mod imp {
    use super::sys::*;
    use super::*;
    use crate::util::{istarts, time_ms};
    use std::ffi::{c_char, c_int, c_void, CStr, CString};

    unsafe fn shared<'a>(c: *mut JSContext) -> &'a Shared {
        &*(JS_GetContextOpaque(c) as *const Shared)
    }

    /// Argumentos de uma nativa.
    struct A<'a> {
        c: *mut JSContext,
        v: &'a [JSValue],
    }
    impl A<'_> {
        fn int(&self, i: usize) -> i32 {
            let mut r = 0;
            if let Some(v) = self.v.get(i) {
                unsafe { JS_ToInt32(self.c, &mut r, *v) };
            }
            r
        }
        fn b(&self, i: usize) -> bool {
            self.v.get(i).is_some_and(|v| unsafe { JS_ToBool(self.c, *v) } > 0)
        }
        fn s(&self, i: usize) -> Option<String> {
            let v = *self.v.get(i)?;
            unsafe { to_string(self.c, v) }
        }
        fn node(&self, d: &Doc, i: usize) -> NodeId {
            let id = self.int(i) as u32;
            if d.valid(id) {
                id
            } else {
                NONE
            }
        }
        fn str(&self, s: &str) -> JSValue {
            unsafe { JS_NewStringLen(self.c, s.as_ptr() as *const c_char, s.len()) }
        }
        fn arr_int(&self, v: &[i32]) -> JSValue {
            unsafe {
                let a = JS_NewArray(self.c);
                for (i, x) in v.iter().enumerate() {
                    JS_SetPropertyUint32(self.c, a, i as u32, int(*x));
                }
                a
            }
        }
    }
    unsafe fn to_string(c: *mut JSContext, v: JSValue) -> Option<String> {
        let mut len = 0usize;
        let p = JS_ToCStringLen2(c, &mut len, v, 0);
        if p.is_null() {
            // toString lancou: nao deixa a excecao pendente vazar para quem
            // chamou (um native que retorna valor normal com excecao armada
            // corrompe o estado do QuickJS)
            vq_free(c, JS_GetException(c));
            return None;
        }
        let s = String::from_utf8_lossy(std::slice::from_raw_parts(p as *const u8, len)).into_owned();
        JS_FreeCString(c, p);
        Some(s)
    }
    fn cs(s: &str) -> CString {
        CString::new(s.replace('\0', "")).unwrap_or_default()
    }

    macro_rules! native {
        ($name:ident, |$sh:ident, $a:ident| $body:expr) => {
            unsafe extern "C" fn $name(c: *mut JSContext, _this: JSValue, argc: c_int, argv: *mut JSValue) -> JSValue {
                let v: &[JSValue] = if argc > 0 && !argv.is_null() { std::slice::from_raw_parts(argv, argc as usize) } else { &[] };
                let $a = A { c, v };
                let $sh = shared(c);
                #[allow(unused_unsafe)]
                unsafe {
                    $body
                }
            }
        };
    }

    // ------------------------------------------------------------ nativas
    native!(n_node_type, |sh, a| {
        let d = sh.doc.borrow();
        let n = a.node(&d, 0);
        int(if n != NONE { d.n(n).typ as i32 } else { 0 })
    });
    native!(n_tag, |sh, a| {
        let d = sh.doc.borrow();
        let n = a.node(&d, 0);
        if n == NONE || !d.n(n).is_elem() {
            return a.str("");
        }
        a.str(&d.n(n).tag.to_ascii_uppercase())
    });
    fn rel(sh: &Shared, a: &A, f: fn(&crate::dom::Node) -> NodeId) -> JSValue {
        let d = sh.doc.borrow();
        let n = a.node(&d, 0);
        int(if n != NONE { f(d.n(n)) as i32 } else { 0 })
    }
    native!(n_parent, |sh, a| rel(sh, &a, |n| n.parent));
    native!(n_first, |sh, a| rel(sh, &a, |n| n.first));
    native!(n_last, |sh, a| rel(sh, &a, |n| n.last));
    native!(n_next, |sh, a| rel(sh, &a, |n| n.next));
    native!(n_prev, |sh, a| rel(sh, &a, |n| n.prev));
    native!(n_attr, |sh, a| {
        let name = a.s(1).unwrap_or_default().to_ascii_lowercase();
        let d = sh.doc.borrow();
        match d.attr(a.node(&d, 0), &name) {
            Some(v) => a.str(v),
            None => NULL,
        }
    });
    native!(n_set_attr, |sh, a| {
        let (Some(name), Some(val)) = (a.s(1), a.s(2)) else { return UNDEFINED };
        let mut d = sh.doc.borrow_mut();
        let n = a.node(&d, 0);
        if n != NONE && d.n(n).is_elem() {
            d.set_attr(n, &name, &val);
            let ln = name.to_ascii_lowercase();
            if ln == "value" && d.is(n, "input") {
                d.nm(n).value = None;
            }
            if d.is(n, "img") && (ln == "src" || ln == "srcset") {
                d.nm(n).img = None;
            }
            if ln == "checked" {
                d.nm(n).touched = false;
            }
            d.dirty = true;
        }
        UNDEFINED
    });
    native!(n_del_attr, |sh, a| {
        let Some(name) = a.s(1) else { return UNDEFINED };
        let mut d = sh.doc.borrow_mut();
        let n = a.node(&d, 0);
        if n != NONE {
            d.del_attr(n, &name.to_ascii_lowercase());
            d.dirty = true;
        }
        UNDEFINED
    });
    native!(n_attrs, |sh, a| {
        let d = sh.doc.borrow();
        let n = a.node(&d, 0);
        let arr = JS_NewArray(a.c);
        if n != NONE {
            for (i, at) in d.n(n).attrs.iter().enumerate() {
                JS_SetPropertyUint32(a.c, arr, (2 * i) as u32, a.str(at.name));
                JS_SetPropertyUint32(a.c, arr, (2 * i + 1) as u32, a.str(&at.value));
            }
        }
        arr
    });
    native!(n_text, |sh, a| {
        let d = sh.doc.borrow();
        let n = a.node(&d, 0);
        if n == NONE {
            return a.str("");
        }
        a.str(&d.text_of(n))
    });
    native!(n_set_text, |sh, a| {
        let Some(s) = a.s(1) else { return UNDEFINED };
        let mut d = sh.doc.borrow_mut();
        let n = a.node(&d, 0);
        if n != NONE {
            if d.focus != NONE && !connected(&d, d.focus) {
                d.focus = NONE;
            }
            d.set_text(n, &s);
            d.dirty = true;
        }
        UNDEFINED
    });
    native!(n_create, |sh, a| {
        let Some(tag) = a.s(0) else { return int(0) };
        let mut d = sh.doc.borrow_mut();
        let n = d.new_node(crate::dom::N_ELEM, Some(&tag));
        if d.is(n, "script") {
            d.nm(n).flags |= crate::dom::NF_JS_INSERTED;
        }
        int(n as i32)
    });
    native!(n_create_text, |sh, a| {
        let s = a.s(0).unwrap_or_default();
        int(sh.doc.borrow_mut().new_text(&s) as i32)
    });
    native!(n_create_comment, |sh, a| {
        let s = a.s(0).unwrap_or_default();
        let mut d = sh.doc.borrow_mut();
        let n = d.new_node(crate::dom::N_COMMENT, None);
        d.nm(n).text = s;
        int(n as i32)
    });
    native!(n_create_frag, |sh, _a| int(sh.doc.borrow_mut().new_node(crate::dom::N_FRAG, Some("#fragment")) as i32));
    native!(n_insert, |sh, a| {
        let mut d = sh.doc.borrow_mut();
        let p = a.node(&d, 0);
        let k = a.node(&d, 1);
        let before = if a.v.len() > 2 { a.node(&d, 2) } else { NONE };
        if p == NONE || k == NONE {
            return vq_throw_type(a.c, c"insert: nodo invalido".as_ptr());
        }
        let mut x = p;
        while x != NONE {
            if x == k {
                return vq_throw_type(a.c, c"HierarchyRequestError".as_ptr());
            }
            x = d.n(x).parent;
        }
        let frag = d.n(k).typ == crate::dom::N_FRAG;
        let (first, last) = if frag { (d.n(k).first, d.n(k).last) } else { (k, k) };
        d.insert(p, k, before);
        if connected(&d, p) {
            let mut x = first;
            while x != NONE {
                check_scripts(sh, &mut d, x);
                if x == last {
                    break;
                }
                x = d.n(x).next;
            }
        }
        d.dirty = true;
        UNDEFINED
    });
    native!(n_remove, |sh, a| {
        let mut d = sh.doc.borrow_mut();
        let n = a.node(&d, 0);
        if n != NONE {
            if d.focus == n {
                d.focus = NONE;
            }
            d.remove(n);
            d.dirty = true;
        }
        UNDEFINED
    });
    native!(n_html, |sh, a| {
        let d = sh.doc.borrow();
        let n = a.node(&d, 0);
        if n == NONE {
            return a.str("");
        }
        let mut s = String::new();
        d.serialize(n, &mut s, a.b(1));
        a.str(&s)
    });
    native!(n_set_html, |sh, a| {
        let Some(s) = a.s(1) else { return UNDEFINED };
        let mut d = sh.doc.borrow_mut();
        let n = a.node(&d, 0);
        if n != NONE {
            while d.n(n).first != NONE {
                let f = d.n(n).first;
                d.remove(f);
            }
            d.parse_into(n, NONE, &s);
            // scripts via innerHTML nao executam (como nos navegadores)
            let mut x = d.n(n).first;
            while x != NONE {
                mark_scripts_done(&mut d, x);
                x = d.n(x).next;
            }
            d.dirty = true;
        }
        UNDEFINED
    });
    native!(n_insert_html, |sh, a| {
        let (Some(pos), Some(s)) = (a.s(1), a.s(2)) else { return UNDEFINED };
        let mut d = sh.doc.borrow_mut();
        let n = a.node(&d, 0);
        if n == NONE {
            return UNDEFINED;
        }
        let (parent, before) = match pos.to_ascii_lowercase().as_str() {
            "beforebegin" => (d.n(n).parent, n),
            "afterbegin" => (n, d.n(n).first),
            "beforeend" => (n, NONE),
            "afterend" => (d.n(n).parent, d.n(n).next),
            _ => (NONE, NONE),
        };
        if parent != NONE {
            let mark = if before != NONE { d.n(before).prev } else { d.n(parent).last };
            d.parse_into(parent, before, &s);
            let mut x = if mark != NONE { d.n(mark).next } else { d.n(parent).first };
            while x != NONE && x != before {
                mark_scripts_done(&mut d, x);
                x = d.n(x).next;
            }
        }
        d.dirty = true;
        UNDEFINED
    });
    native!(n_qsa, |sh, a| {
        let Some(sel) = a.s(1) else { return JS_NewArray(a.c) };
        let d = sh.doc.borrow();
        let root = a.node(&d, 0);
        if root == NONE {
            return JS_NewArray(a.c);
        }
        let first = a.b(2);
        match crate::css::css_query(&d, root, &sel, if first { 1 } else { usize::MAX }) {
            None => NULL,
            Some(v) => {
                let ids: Vec<i32> = v.into_iter().map(|x| x as i32).collect();
                a.arr_int(&ids)
            }
        }
    });
    native!(n_matches, |sh, a| {
        let Some(sel) = a.s(1) else { return int(0) };
        let d = sh.doc.borrow();
        let n = a.node(&d, 0);
        int(if n != NONE && d.n(n).is_elem() { crate::css::css_match(&d, n, &sel) } else { 0 })
    });
    native!(n_by_id, |sh, a| {
        let Some(id) = a.s(0) else { return int(0) };
        let d = sh.doc.borrow();
        int(d.by_id(d.root, &id) as i32)
    });
    native!(n_rect, |sh, a| {
        let d = sh.doc.borrow();
        let n = a.node(&d, 0);
        let v = if n != NONE && d.n(n).cs.is_some() {
            let x = d.n(n);
            [x.bx, x.by, x.bw, x.bh]
        } else {
            [0; 4]
        };
        a.arr_int(&v)
    });
    native!(n_computed, |sh, a| {
        let p = a.s(1).unwrap_or_default();
        let d = sh.doc.borrow();
        let n = a.node(&d, 0);
        if n == NONE {
            return a.str("");
        }
        a.str(&crate::css::computed(&d, n, &p))
    });
    native!(n_value, |sh, a| {
        let d = sh.doc.borrow();
        let n = a.node(&d, 0);
        if n == NONE {
            return a.str("");
        }
        let nd = d.n(n);
        if let Some(v) = &nd.value {
            return a.str(v);
        }
        if nd.is("textarea") {
            return a.str(&d.text_of(n));
        }
        match nd.attr("value") {
            Some(v) => a.str(v),
            None if nd.is("option") => a.str(d.text_of(n).trim()),
            None => a.str(""),
        }
    });
    native!(n_set_value, |sh, a| {
        let Some(s) = a.s(1) else { return UNDEFINED };
        let mut d = sh.doc.borrow_mut();
        let n = a.node(&d, 0);
        if n != NONE {
            d.nm(n).value = Some(s);
            d.dirty = true;
        }
        UNDEFINED
    });
    native!(n_checked, |sh, a| {
        let d = sh.doc.borrow();
        let n = a.node(&d, 0);
        boolean(n != NONE && d.n(n).is_checked())
    });
    native!(n_set_checked, |sh, a| {
        let mut d = sh.doc.borrow_mut();
        let n = a.node(&d, 0);
        if n != NONE {
            let v = a.b(1);
            let nd = d.nm(n);
            nd.checked = v;
            nd.touched = true;
            d.dirty = true;
        }
        UNDEFINED
    });
    native!(n_clone, |sh, a| {
        let mut d = sh.doc.borrow_mut();
        let n = a.node(&d, 0);
        if n == NONE {
            return int(0);
        }
        int(d.clone_node(n, a.b(1)) as i32)
    });
    native!(n_doc, |sh, _a| int(sh.doc.borrow().root as i32));
    native!(n_url, |sh, a| a.str(&sh.host.url()));
    native!(n_set_url, |sh, a| {
        if let Some(u) = a.s(0) {
            sh.host.set_url(&u);
        }
        UNDEFINED
    });
    native!(n_resolve, |sh, a| {
        let base = a.s(0).filter(|b| !b.is_empty()).unwrap_or_else(|| sh.host.url());
        match a.s(1).and_then(|r| crate::url::resolve(&base, &r)) {
            Some(u) => a.str(&u),
            None => NULL,
        }
    });
    native!(n_navigate, |sh, a| {
        if let Some(u) = a.s(0) {
            if istarts(&u, "javascript:") {
                // roda depois: o laco chama eval_url
                sh.host.navigate(&u);
            } else if let Some(out) = crate::url::resolve(&sh.host.url(), &u) {
                sh.host.navigate(&out);
            }
        }
        UNDEFINED
    });
    native!(n_back, |sh, _a| {
        sh.host.navigate("vela:back");
        UNDEFINED
    });
    native!(n_title, |sh, a| {
        let t = sh.doc.borrow().title.clone();
        a.str(&t)
    });
    native!(n_set_title, |sh, a| {
        if let Some(t) = a.s(0) {
            sh.doc.borrow_mut().title = crate::util::prefix_bytes(&t, 255).to_string();
            sh.host.title_changed();
        }
        UNDEFINED
    });
    native!(n_log, |sh, a| {
        let lvl = a.int(0);
        let m = a.s(1).unwrap_or_default();
        sh.host.log(lvl, &m);
        if lvl >= 2 {
            *sh.status.borrow_mut() = format!("Console: {}", crate::util::prefix_bytes(&m, 150));
        }
        UNDEFINED
    });
    native!(n_open_tab, |sh, a| {
        if let Some(u) = a.s(0) {
            if istarts(&u, "http://") || istarts(&u, "https://") {
                sh.host.open_tab(&u);
            }
        }
        UNDEFINED
    });
    native!(n_alert, |sh, a| {
        let m = a.s(0).unwrap_or_default();
        sh.host.status(&m);
        println!("[vela/js] alert: {m}");
        UNDEFINED
    });
    native!(n_now, |_sh, a| vq_int64(a.c, time_ms() as i64));
    native!(n_fetch, |sh, a| {
        let Some(u) = a.s(0) else { return NULL };
        let top = sh.host.url();
        let f = Fetch {
            url: u,
            method: a.s(1).unwrap_or_else(|| "GET".into()),
            body: a.s(2).map(|b| b.into_bytes()),
            ctype: a.s(3),
            top: Some(top),
            rtype: ResourceType::Xhr,
        };
        let r = sh.host.fetch(&f);
        sh.deadline.set(time_ms() + 5000); // a rede nao conta no tempo do script
        if !r.err.is_empty() {
            return NULL;
        }
        let arr = JS_NewArray(a.c);
        JS_SetPropertyUint32(a.c, arr, 0, int(r.status as i32));
        JS_SetPropertyUint32(a.c, arr, 1, a.str(&r.text()));
        JS_SetPropertyUint32(a.c, arr, 2, a.str(&r.url));
        JS_SetPropertyUint32(a.c, arr, 3, a.str(&r.ctype));
        arr
    });
    native!(n_cookie, |sh, a| {
        let u = sh.host.url();
        a.str(&sh.host.cookie(&u))
    });
    native!(n_set_cookie, |sh, a| {
        if let Some(s) = a.s(0) {
            let u = sh.host.url();
            sh.host.set_cookie(&u, &s);
        }
        UNDEFINED
    });
    native!(n_viewport, |sh, a| {
        let (w, h, s) = sh.host.viewport();
        a.arr_int(&[w, h, s])
    });
    native!(n_scroll_to, |sh, a| {
        sh.host.scroll_to(a.int(0));
        UNDEFINED
    });
    // estado da imagem de um <img>: 0 carregando, 1 ok, 2 erro
    native!(n_img_state, |sh, a| {
        let d = sh.doc.borrow();
        let n = a.node(&d, 0);
        if n == NONE {
            return int(0);
        }
        let nd = d.n(n);
        match &nd.img {
            Some(im) => int(im.state.get() as i32),
            None => int(if nd.attr("src").is_none() && nd.attr("srcset").is_none() { 2 } else { 0 }),
        }
    });
    native!(n_css_supports, |_sh, a| boolean(a.s(0).is_some_and(|q| crate::css::supports(&q))));
    native!(n_media, |_sh, a| boolean(a.s(0).is_some_and(|q| crate::css::media_ok(&q))));
    native!(n_focus, |sh, a| {
        let mut d = sh.doc.borrow_mut();
        let n = a.node(&d, 0);
        if n != NONE {
            d.focus = if d.is(n, "input") || d.is(n, "textarea") { n } else { NONE };
            d.dirty = true;
        }
        UNDEFINED
    });
    native!(n_focused, |sh, _a| int(sh.doc.borrow().focus as i32));
    native!(n_hit, |sh, a| int(sh.host.hit(a.int(0), a.int(1)) as i32));
    native!(n_submit, |sh, a| {
        let f = {
            let d = sh.doc.borrow();
            a.node(&d, 0)
        };
        if f != NONE {
            sh.host.submit(f);
        }
        UNDEFINED
    });
    native!(n_current_script, |sh, _a| int(sh.cur_script.get() as i32));
    native!(n_write, |sh, a| {
        let Some(s) = a.s(0) else { return UNDEFINED };
        let cur = sh.cur_script.get();
        if !sh.loading.get() || cur == NONE {
            return UNDEFINED;
        }
        let mut d = sh.doc.borrow_mut();
        if !d.valid(cur) || d.n(cur).parent == NONE {
            return UNDEFINED;
        }
        let parent = d.n(cur).parent;
        let after = if sh.write_after.get() != NONE && d.valid(sh.write_after.get()) { sh.write_after.get() } else { cur };
        let before = d.n(after).next;
        d.parse_into(parent, before, &s);
        let last = if before != NONE { d.n(before).prev } else { d.n(parent).last };
        let mut x = d.n(after).next;
        while x != NONE && x != before {
            check_scripts(sh, &mut d, x);
            x = d.n(x).next;
        }
        sh.write_after.set(last);
        d.dirty = true;
        UNDEFINED
    });
    native!(n_random, |_sh, a| {
        let n = a.int(0);
        let n = if (0..=4096).contains(&n) { n as usize } else { 0 };
        let mut buf = vec![0u8; n];
        let _ = getrandom::getrandom(&mut buf);
        let v: Vec<i32> = buf.into_iter().map(|b| b as i32).collect();
        a.arr_int(&v)
    });

    const NATIVES: &[(&CStr, JSCFunction, c_int)] = &[
        (c"nodeType", n_node_type, 1),
        (c"tag", n_tag, 1),
        (c"parent", n_parent, 1),
        (c"first", n_first, 1),
        (c"last", n_last, 1),
        (c"next", n_next, 1),
        (c"prev", n_prev, 1),
        (c"attr", n_attr, 2),
        (c"setAttr", n_set_attr, 3),
        (c"delAttr", n_del_attr, 2),
        (c"attrs", n_attrs, 1),
        (c"text", n_text, 1),
        (c"setText", n_set_text, 2),
        (c"create", n_create, 1),
        (c"createText", n_create_text, 1),
        (c"createComment", n_create_comment, 1),
        (c"createFrag", n_create_frag, 0),
        (c"insert", n_insert, 3),
        (c"remove", n_remove, 1),
        (c"html", n_html, 2),
        (c"setHtml", n_set_html, 2),
        (c"insertHtml", n_insert_html, 3),
        (c"qsa", n_qsa, 3),
        (c"matches", n_matches, 2),
        (c"byId", n_by_id, 1),
        (c"rect", n_rect, 1),
        (c"computed", n_computed, 2),
        (c"value", n_value, 1),
        (c"setValue", n_set_value, 2),
        (c"checked", n_checked, 1),
        (c"setChecked", n_set_checked, 2),
        (c"clone", n_clone, 2),
        (c"doc", n_doc, 0),
        (c"url", n_url, 0),
        (c"setUrl", n_set_url, 1),
        (c"resolve", n_resolve, 2),
        (c"navigate", n_navigate, 1),
        (c"back", n_back, 0),
        (c"title", n_title, 0),
        (c"setTitle", n_set_title, 1),
        (c"log", n_log, 2),
        (c"alert", n_alert, 1),
        (c"openTab", n_open_tab, 1),
        (c"now", n_now, 0),
        (c"fetch", n_fetch, 4),
        (c"cookie", n_cookie, 0),
        (c"setCookie", n_set_cookie, 1),
        (c"viewport", n_viewport, 0),
        (c"scrollTo", n_scroll_to, 1),
        (c"media", n_media, 1),
        (c"cssSupports", n_css_supports, 1),
        (c"imgState", n_img_state, 1),
        (c"focus", n_focus, 1),
        (c"focused", n_focused, 0),
        (c"hit", n_hit, 2),
        (c"submit", n_submit, 1),
        (c"currentScript", n_current_script, 0),
        (c"write", n_write, 1),
        (c"random", n_random, 1),
    ];

    // ------------------------------------------------------------ runtime
    unsafe extern "C" fn interrupt(_rt: *mut JSRuntime, o: *mut c_void) -> c_int {
        let sh = &*(o as *const Shared);
        let d = sh.deadline.get();
        (d != 0 && time_ms() > d) as c_int
    }

    unsafe fn report(c: *mut JSContext) {
        let sh = shared(c);
        let ex = JS_GetException(c);
        let m = to_string(c, ex).unwrap_or_else(|| "?".into());
        let mut st = String::new();
        if ex.is_object() {
            let s = JS_GetPropertyStr(c, ex, c"stack".as_ptr());
            if !s.is_undefined() {
                st = to_string(c, s).unwrap_or_default();
            }
            vq_free(c, s);
        }
        sh.host.log(2, &format!("{m}\n{st}"));
        *sh.status.borrow_mut() = format!("Erro de script: {}", crate::util::prefix_bytes(&m, 140));
        vq_free(c, ex);
    }

    /// promessa rejeitada sem .catch(): vai para o log
    unsafe extern "C" fn rejection(c: *mut JSContext, _p: JSValue, reason: JSValue, handled: c_int, _o: *mut c_void) {
        if handled != 0 {
            return;
        }
        let sh = shared(c);
        // O QuickJS chama isto no meio de reject(), as vezes com uma excecao
        // pendente sendo propagada. Rodar JS aqui (toString/stack) pode lancar
        // de novo -- p.ex. "interrupted" depois do prazo -- e o JS_Throw
        // liberaria a excecao em uso (use-after-free; globo.com derrubava o
        // navegador). Entao: guarda a pendente, roda sem prazo, descarta o que
        // lancar e devolve a original.
        let pending = if JS_HasException(c) != 0 { Some(JS_GetException(c)) } else { None };
        let dl = sh.deadline.replace(0);
        let m = to_string(c, reason).unwrap_or_else(|| "?".into());
        let mut st = String::new();
        if reason.is_object() {
            let s = JS_GetPropertyStr(c, reason, c"stack".as_ptr());
            if s.is_string() {
                st = to_string(c, s).unwrap_or_default();
            }
            vq_free(c, s);
        }
        if JS_HasException(c) != 0 {
            vq_free(c, JS_GetException(c));
        }
        sh.deadline.set(dl);
        if let Some(e) = pending {
            JS_Throw(c, e);
        }
        sh.host.log(1, &format!("promessa rejeitada: {m}\n{st}"));
    }

    unsafe extern "C" fn mod_normalize(c: *mut JSContext, base: *const c_char, name: *const c_char, _o: *mut c_void) -> *mut c_char {
        let sh = shared(c);
        let name = CStr::from_ptr(name).to_string_lossy().into_owned();
        let base = if base.is_null() { String::new() } else { CStr::from_ptr(base).to_string_lossy().into_owned() };
        let bare = !(name.starts_with('.') || name.starts_with('/') || istarts(&name, "http://") || istarts(&name, "https://"));
        if bare {
            for (k, u) in sh.imap.borrow().iter() {
                if *k == name {
                    return js_strdup(c, cs(u).as_ptr());
                }
                if k.ends_with('/') && name.starts_with(k.as_str()) {
                    return js_strdup(c, cs(&format!("{u}{}", &name[k.len()..])).as_ptr());
                }
            }
        }
        let b = if istarts(&base, "http://") || istarts(&base, "https://") { base } else { sh.host.url() };
        match crate::url::resolve(&b, &name) {
            Some(mut out) => {
                if let Some(h) = out.find('#') {
                    out.truncate(h);
                }
                js_strdup(c, cs(&out).as_ptr())
            }
            None => js_strdup(c, cs(&name).as_ptr()),
        }
    }

    unsafe fn compile_module(c: *mut JSContext, src: &str, name: &str) -> *mut JSModuleDef {
        let s = cs(src);
        let n = cs(name);
        let f = JS_Eval(c, s.as_ptr(), s.as_bytes().len(), n.as_ptr(), EVAL_TYPE_MODULE | EVAL_FLAG_COMPILE_ONLY);
        if f.is_exception() {
            return std::ptr::null_mut();
        }
        let m = vq_ptr(f) as *mut JSModuleDef;
        let meta = JS_GetImportMeta(c, m);
        let u = name.to_string();
        JS_SetPropertyStr(c, meta, c"url".as_ptr(), JS_NewStringLen(c, u.as_ptr() as *const c_char, u.len()));
        vq_free(c, meta);
        vq_free(c, f);
        m
    }

    unsafe extern "C" fn mod_loader(c: *mut JSContext, name: *const c_char, _o: *mut c_void) -> *mut JSModuleDef {
        let sh = shared(c);
        let name = CStr::from_ptr(name).to_string_lossy().into_owned();
        if istarts(&name, "data:") {
            let Some((_, body)) = crate::util::data_url(&name) else {
                vq_throw_ref(c, c"data: URL invalida".as_ptr());
                return std::ptr::null_mut();
            };
            return compile_module(c, &String::from_utf8_lossy(&body), &name);
        }
        let f = Fetch::get(&name, Some(&sh.host.url()), ResourceType::Script);
        let r = sh.host.fetch(&f);
        sh.deadline.set(time_ms() + 15000);
        if !r.err.is_empty() || r.status != 200 {
            vq_throw_ref(c, cs(&format!("nao foi possivel carregar o modulo '{name}'")).as_ptr());
            return std::ptr::null_mut();
        }
        compile_module(c, &r.text(), &name)
    }

    /// Runtime JS de uma aba.
    pub struct Js {
        rt: *mut JSRuntime,
        ctx: *mut JSContext,
        sh: Box<Shared>,
    }

    impl Drop for Js {
        fn drop(&mut self) {
            unsafe {
                JS_FreeContext(self.ctx);
                JS_FreeRuntime(self.rt);
            }
        }
    }

    impl Js {
        /// Novo contexto para a pagina (roda o prelude).
        pub fn new(doc: Rc<RefCell<Doc>>, host: Rc<dyn Host>) -> Option<Js> {
            unsafe {
                debug_assert_eq!(vq_sizeof_value(), std::mem::size_of::<JSValue>());
                let rt = JS_NewRuntime();
                if rt.is_null() {
                    return None;
                }
                let ctx = JS_NewContext(rt);
                if ctx.is_null() {
                    JS_FreeRuntime(rt);
                    return None;
                }
                let sh = Box::new(Shared {
                    doc,
                    host,
                    deadline: Default::default(),
                    cur_script: Default::default(),
                    write_after: Default::default(),
                    loading: std::cell::Cell::new(true),
                    script_q: Default::default(),
                    imap: Default::default(),
                    status: Default::default(),
                    strikes: Default::default(),
                });
                let p = &*sh as *const Shared as *mut c_void;
                // desktop: ate 1 GB por aba, como os outros navegadores
                JS_SetMemoryLimit(rt, 1024 << 20);
                JS_SetMaxStackSize(rt, 6 << 20);
                JS_SetInterruptHandler(rt, Some(interrupt), p);
                JS_SetModuleLoaderFunc(rt, Some(mod_normalize), Some(mod_loader), p);
                JS_SetHostPromiseRejectionTracker(rt, Some(rejection), p);
                JS_SetContextOpaque(ctx, p);
                let js = Js { rt, ctx, sh };
                let g = JS_GetGlobalObject(ctx);
                let v = JS_NewObject(ctx);
                for (name, f, n) in NATIVES {
                    JS_SetPropertyStr(ctx, v, name.as_ptr(), vq_cfunc(ctx, *f, name.as_ptr(), *n));
                }
                JS_SetPropertyStr(ctx, g, c"__vela".as_ptr(), v);
                vq_free(ctx, g);
                js.with_deadline(5000, || {
                    let src = cs(&prelude());
                    let r = JS_Eval(ctx, src.as_ptr(), src.as_bytes().len(), c"prelude.js".as_ptr(), EVAL_TYPE_GLOBAL);
                    if r.is_exception() {
                        report(ctx);
                    }
                    vq_free(ctx, r);
                });
                Some(js)
            }
        }

        fn with_deadline<R>(&self, ms: u64, f: impl FnOnce() -> R) -> R {
            unsafe { JS_UpdateStackTop(self.rt) };
            let d = time_ms() + ms;
            self.sh.deadline.set(d);
            let r = f();
            self.run_jobs();
            self.sh.deadline.set(0);
            if time_ms() > d {
                self.sh.strikes.set(self.sh.strikes.get() + 1);
            } else {
                self.sh.strikes.set(0);
            }
            r
        }

        fn run_jobs(&self) {
            unsafe {
                let mut c2: *mut JSContext = std::ptr::null_mut();
                for _ in 0..20000 {
                    if JS_IsJobPending(self.rt) == 0 {
                        break;
                    }
                    let r = JS_ExecutePendingJob(self.rt, &mut c2);
                    if r < 0 {
                        report(c2);
                    }
                    if r == 0 {
                        break;
                    }
                }
            }
        }

        unsafe fn call_global(&self, f: &CStr, args: &mut [JSValue]) -> JSValue {
            let c = self.ctx;
            let g = JS_GetGlobalObject(c);
            let func = JS_GetPropertyStr(c, g, f.as_ptr());
            let mut r = UNDEFINED;
            if JS_IsFunction(c, func) != 0 {
                r = JS_Call(c, func, g, args.len() as c_int, args.as_mut_ptr());
                if r.is_exception() {
                    report(c);
                    r = UNDEFINED;
                }
            }
            vq_free(c, func);
            vq_free(c, g);
            r
        }
        fn jstr(&self, s: &str) -> JSValue {
            unsafe { JS_NewStringLen(self.ctx, s.as_ptr() as *const c_char, s.len()) }
        }

        pub fn run_script(&self, src: &str, name: &str, script: NodeId) {
            self.sh.cur_script.set(script);
            self.sh.write_after.set(NONE);
            if script != NONE {
                if let Ok(mut d) = self.sh.doc.try_borrow_mut() {
                    if d.valid(script) {
                        d.nm(script).flags |= crate::dom::NF_SCRIPT_DONE;
                    }
                }
            }
            self.with_deadline(SCRIPT_MS, || unsafe {
                let s = cs(src);
                let n = cs(name);
                let r = JS_Eval(self.ctx, s.as_ptr(), s.as_bytes().len(), n.as_ptr(), EVAL_TYPE_GLOBAL);
                if r.is_exception() {
                    report(self.ctx);
                }
                vq_free(self.ctx, r);
            });
            self.sh.cur_script.set(NONE);
        }

        /// `<script type=module>`: espera a promessa da avaliacao
        pub fn run_module(&self, src: &str, name: &str, script: NodeId) {
            self.sh.cur_script.set(NONE);
            self.sh.write_after.set(NONE);
            let mut url = name.to_string();
            if script != NONE {
                if let Ok(mut d) = self.sh.doc.try_borrow_mut() {
                    if d.valid(script) {
                        d.nm(script).flags |= crate::dom::NF_SCRIPT_DONE;
                        if d.attr(script, "src").is_none() {
                            if let Some(h) = url.find('#') {
                                url.truncate(h);
                            }
                        }
                    }
                }
            }
            self.with_deadline(SCRIPT_MS, || unsafe {
                let c = self.ctx;
                let s = cs(src);
                let n = cs(name);
                let mut r = JS_Eval(c, s.as_ptr(), s.as_bytes().len(), n.as_ptr(), EVAL_TYPE_MODULE | EVAL_FLAG_COMPILE_ONLY);
                if !r.is_exception() {
                    let meta = JS_GetImportMeta(c, vq_ptr(r) as *mut JSModuleDef);
                    JS_SetPropertyStr(c, meta, c"url".as_ptr(), self.jstr(&url));
                    vq_free(c, meta);
                    r = JS_EvalFunction(c, r);
                }
                if r.is_exception() {
                    report(c);
                } else {
                    self.run_jobs();
                    if JS_PromiseState(c, r) == PROMISE_REJECTED {
                        let e = JS_PromiseResult(c, r);
                        JS_Throw(c, e);
                        report(c);
                    }
                }
                vq_free(c, r);
            });
        }

        /// import maps: "especificador" -> URL (prefixos terminados em '/')
        pub fn set_importmap(&self, json: &str) {
            let Some(p) = json.find("\"imports\"") else { return };
            let Some(b) = json[p + 9..].find('{') else { return };
            let body = &json[p + 9 + b + 1..];
            let body = &body[..body.find('}').unwrap_or(body.len())];
            let parts: Vec<&str> = body.split('"').collect();
            let base = self.sh.host.url();
            let mut im = self.sh.imap.borrow_mut();
            let mut i = 1;
            while i + 2 < parts.len() && im.len() < 64 {
                let (k, v) = (parts[i], parts[i + 2]);
                im.push((k.to_string(), crate::url::resolve(&base, v).unwrap_or_else(|| v.to_string())));
                i += 4;
            }
        }

        /// DOMContentLoaded + load
        pub fn fire_loaded(&self) {
            self.sh.loading.set(false);
            self.with_deadline(EVENT_MS * 2, || unsafe {
                let r = self.call_global(c"__vela_loaded", &mut []);
                vq_free(self.ctx, r);
            });
        }

        /// evento de interface; true = preventDefault
        pub fn dispatch(&self, target: NodeId, ty: &str, x: i32, y: i32) -> bool {
            if target == NONE {
                return false;
            }
            self.with_deadline(EVENT_MS, || unsafe {
                let mut a = [int(target as i32), self.jstr(ty), int(x), int(y)];
                let r = self.call_global(c"__vela_dispatch", &mut a);
                let p = JS_ToBool(self.ctx, r) > 0;
                vq_free(self.ctx, r);
                vq_free(self.ctx, a[1]);
                p
            })
        }

        /// evento simples (load/error), sem bolha
        pub fn fire(&self, target: NodeId, ty: &str) {
            if target == NONE {
                return;
            }
            self.with_deadline(EVENT_MS, || unsafe {
                let mut a = [int(target as i32), self.jstr(ty)];
                let r = self.call_global(c"__vela_fire", &mut a);
                vq_free(self.ctx, r);
                vq_free(self.ctx, a[1]);
            });
        }

        /// keydown; true = preventDefault
        pub fn key(&self, target: NodeId, key: &str, code: i32) -> bool {
            self.with_deadline(EVENT_MS, || unsafe {
                let mut a = [int(target as i32), self.jstr(key), int(code)];
                let r = self.call_global(c"__vela_key", &mut a);
                let p = JS_ToBool(self.ctx, r) > 0;
                vq_free(self.ctx, r);
                vq_free(self.ctx, a[1]);
                p
            })
        }

        /// roda timers; devolve ms ate o proximo (-1 nenhum)
        pub fn tick(&self, now: u64) -> i32 {
            if self.sh.strikes.get() >= MAX_STRIKES {
                // pagina presa: para os timers (como o "pagina nao responde"
                // dos outros navegadores, mas sem travar a janela)
                self.sh.strikes.set(0);
                unsafe {
                    let r = self.call_global(c"__vela_halt", &mut []);
                    vq_free(self.ctx, r);
                }
                self.sh.host.status("Scripts da pagina parados: estavam travando o navegador");
                return -1;
            }
            self.with_deadline(EVENT_MS, || unsafe {
                let mut a = [vq_int64(self.ctx, now as i64)];
                let r = self.call_global(c"__vela_tick", &mut a);
                let mut next = -1;
                if !r.is_undefined() {
                    JS_ToInt32(self.ctx, &mut next, r);
                }
                vq_free(self.ctx, r);
                next
            })
        }

        /// href="javascript:..."
        pub fn eval_url(&self, code: &str) {
            let code = String::from_utf8_lossy(&crate::util::percent_decode(code.as_bytes())).into_owned();
            self.eval(&code);
        }

        /// avalia codigo e devolve o resultado como texto (console, testes)
        pub fn eval(&self, code: &str) -> Option<String> {
            self.with_deadline(EVENT_MS, || unsafe {
                let s = cs(code);
                let r = JS_Eval(self.ctx, s.as_ptr(), s.as_bytes().len(), c"javascript:".as_ptr(), EVAL_TYPE_GLOBAL);
                let out = if r.is_exception() {
                    report(self.ctx);
                    None
                } else {
                    to_string(self.ctx, r)
                };
                vq_free(self.ctx, r);
                out
            })
        }

        /// `<script>` inserido pelo JS, a executar
        pub fn next_script(&self) -> NodeId {
            loop {
                let Some(n) = self.sh.script_q.borrow_mut().pop_front() else { return NONE };
                let d = self.sh.doc.borrow();
                if d.valid(n) && connected(&d, n) {
                    return n;
                }
            }
        }

        /// ultima mensagem (alert/erro)
        pub fn status(&self) -> String {
            self.sh.status.borrow().clone()
        }
    }
}

#[cfg(all(test, not(vela_nojs)))]
mod tests {
    use super::*;
    use std::cell::Cell;
    struct H {
        url: RefCell<String>,
        nav: RefCell<Vec<String>>,
        title: Cell<bool>,
    }
    impl Host for H {
        fn url(&self) -> String {
            self.url.borrow().clone()
        }
        fn set_url(&self, u: &str) {
            *self.url.borrow_mut() = u.into();
        }
        fn navigate(&self, u: &str) {
            self.nav.borrow_mut().push(u.into());
        }
        fn open_tab(&self, _u: &str) {}
        fn status(&self, _m: &str) {}
        fn title_changed(&self) {
            self.title.set(true);
        }
        fn viewport(&self) -> (i32, i32, i32) {
            (800, 600, 0)
        }
        fn scroll_to(&self, _y: i32) {}
        fn hit(&self, _x: i32, _y: i32) -> NodeId {
            NONE
        }
        fn submit(&self, _f: NodeId) {}
        fn cookie(&self, _u: &str) -> String {
            "a=1".into()
        }
        fn set_cookie(&self, _u: &str, _v: &str) {}
    }

    #[test]
    fn prelude_and_dom() {
        let doc = Rc::new(RefCell::new(crate::dom::parse_html(
            "<!doctype html><title>T</title><div id=a class=x>oi</div><script>1</script>",
            "https://ex.test/p",
        )));
        let h = Rc::new(H { url: RefCell::new("https://ex.test/p".into()), nav: Default::default(), title: Cell::new(false) });
        let js = Js::new(doc.clone(), h.clone()).expect("runtime");
        assert_eq!(js.status(), "");
        assert_eq!(js.eval("document.getElementById('a').textContent").as_deref(), Some("oi"));
        js.run_script(
            "var d=document.createElement('p'); d.id='b'; d.textContent='novo'; document.body.appendChild(d); document.title='Novo';",
            "t.js",
            NONE,
        );
        assert!(doc.borrow().by_id(doc.borrow().root, "b") != NONE);
        assert!(h.title.get());
        assert_eq!(js.eval("document.querySelectorAll('.x').length").as_deref(), Some("1"));
        assert_eq!(js.eval("document.cookie").as_deref(), Some("a=1"));
        // timers e promessas
        js.run_script(
            "window.__t=0; setTimeout(function(){window.__t=1},0); Promise.resolve().then(function(){window.__p=2})",
            "t2.js",
            NONE,
        );
        js.tick(crate::util::time_ms() + 10);
        assert_eq!(js.eval("String(window.__t)+String(window.__p)").as_deref(), Some("12"));
        // laco infinito: o prazo interrompe
        let t0 = std::time::Instant::now();
        js.run_script("while(true){}", "loop.js", NONE);
        assert!(t0.elapsed().as_secs() < 30);
        assert!(js.status().contains("Erro"));
    }

    #[test]
    fn stack_overflow_is_an_exception() {
        // pilha grande como a da thread principal do app (32 MB > limite JS)
        std::thread::Builder::new().stack_size(64 << 20).spawn(stack_overflow_body).unwrap().join().unwrap();
    }
    fn stack_overflow_body() {
        let doc = Rc::new(RefCell::new(crate::dom::parse_html("<!doctype html><p>", "https://ex.test/")));
        let h = Rc::new(H { url: RefCell::new("https://ex.test/".into()), nav: Default::default(), title: Cell::new(false) });
        let js = Js::new(doc.clone(), h).expect("runtime");
        for (i, src) in [
            "function f(){f()} try{f()}catch(e){window.__r=String(e)}",
            "class A{constructor(){new A()}} try{new A()}catch(e){window.__r=String(e)}",
            "function F(){new F()} try{new F()}catch(e){window.__r=String(e)}",
            "function g(){ Promise.reject(1); g() } try{g()}catch(e){window.__r=String(e)}",
            "class B extends HTMLElement{constructor(){super(); document.createElement('x-b')}} customElements.define('x-b',B); try{document.createElement('x-b')}catch(e){window.__r=String(e)}",
            "function h(){ try { h() } finally { } } try{h()}catch(e){window.__r=String(e)}",
            "var k=0; function f(){ try{ f() } catch(e){ if(k++<3000) f() } } f(); window.__r='k'+k",
            "var k=0; function C(){ try{ new C() } catch(e){ if(k++<3000) new C() } } new C(); window.__r='k'+k",
            "var k=0; function P(){ try{ new Promise(function(r){ P() }) } catch(e){ if(k++<3000) P() } } P(); window.__r='k'+k",
            "var k=0; function Q(){ try{ Q.apply(null,[]) } catch(e){ if(k++<3000) Q.call(null) } } Q(); window.__r='k'+k",
        ].iter().enumerate() {
            js.eval("window.__r=undefined");
            js.run_script(src, "o.js", NONE);
            let r = js.eval("String(window.__r)").unwrap_or_default();
            // caso 4: o upgrade do custom element ja captura (reportError)
            assert!(i == 4 || r.contains("stack overflow") || r.starts_with('k'), "caso {i}: {r}");
        }
        // o polyfill de Promise do core-js so entra se faltar isto
        assert_eq!(js.eval("typeof PromiseRejectionEvent").as_deref(), Some("function"));
        assert_eq!(js.eval("/Chrome\\/\\d+/.test(navigator.userAgent)").as_deref(), Some("true"));
    }

    #[test]
    fn load_skips_window_and_stuck_timers_stop() {
        let doc = Rc::new(RefCell::new(crate::dom::parse_html("<!doctype html><img id=i>", "https://ex.test/")));
        let h = Rc::new(H { url: RefCell::new("https://ex.test/".into()), nav: Default::default(), title: Cell::new(false) });
        let js = Js::new(doc.clone(), h).expect("runtime");
        // padrao da globo.com: reagenda no load do window enquanto nao 'complete'
        js.run_script(
            "window.__n=0; const H=()=>{__n++; document.readyState!=='complete'?addEventListener('load',()=>H(),true):0}; H();",
            "g.js",
            NONE,
        );
        let img = doc.borrow().by_id(doc.borrow().root, "i");
        for _ in 0..40 {
            js.fire(img, "load");
        }
        assert_eq!(js.eval("String(__n)").as_deref(), Some("1"));
        js.fire_loaded();
        assert_eq!(js.eval("String(__n)").as_deref(), Some("2"));
        // timer preso em laco: a janela nunca fica mais que EVENT_MS presa
        // e, depois de MAX_STRIKES fatias, os timers sao parados
        js.run_script("setInterval(()=>{for(;;){}},10)", "loop.js", NONE);
        let t0 = std::time::Instant::now();
        for _ in 0..(MAX_STRIKES + 2) {
            let s = std::time::Instant::now();
            js.tick(crate::util::time_ms() + 20);
            assert!(s.elapsed().as_millis() < (EVENT_MS + 500) as u128);
        }
        assert_eq!(js.tick(crate::util::time_ms() + 20), -1);
        assert!(t0.elapsed().as_secs() < 15);
    }
}
