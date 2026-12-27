//! Estado de uma aba visto pelo JS (o [`Host`] do motor) e formularios.
//!
//! O JS roda dentro de chamadas da aplicacao (scripts, eventos, timers);
//! tudo que ele pede ao navegador passa por aqui e so mexe em celulas
//! curtas: navegacao pedida, rolagem, titulo. A aplicacao trata no laco.

use crate::core::Core;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use vela_engine::dom::{Doc, NodeId, NONE, N_ELEM};
use vela_engine::js::Host;
use vela_engine::layout;
use vela_engine::net::Resp;
use vela_engine::paint::DList;
use vela_engine::util::{ieq, url_encode_component};

/// Navegacao pedida (clique, formulario, JS); feita no laco, nunca no meio
/// de um script (o runtime e destruido ao trocar de pagina).
#[derive(Clone, Default, Debug)]
pub struct Pend {
    pub url: String,
    pub method: String,
    pub body: Option<Vec<u8>>,
    pub ctype: String,
    /// 0 mesma aba, 1 aba nova na frente, 2 aba nova em segundo plano
    pub newtab: u8,
}
impl Pend {
    pub fn get(url: &str) -> Pend {
        Pend { url: url.into(), method: "GET".into(), ..Default::default() }
    }
}

/// Entregas da rede para a aba (processadas so quando ela esta ativa: uma
/// aba em segundo plano fica congelada e continua dali ao voltar).
pub enum Delivery {
    Html { nav: u32, url: String, resp: Resp },
    Sheet { gen: u32, idx: usize, resp: Option<Resp> },
    Script { gen: u32, url: String, resp: Option<Resp> },
}

thread_local! {
    static NOTICE: RefCell<(String, u64)> = const { RefCell::new((String::new(), 0)) };
}
/// Aviso temporario no balao (alert(), endereco invalido...).
pub fn notice(m: &str) {
    NOTICE.with(|n| *n.borrow_mut() = (m.to_string(), vela_engine::util::time_ms() + 5000));
}
pub fn notice_now() -> Option<String> {
    NOTICE.with(|n| {
        let mut n = n.borrow_mut();
        if n.0.is_empty() {
            return None;
        }
        if vela_engine::util::time_ms() >= n.1 {
            n.0.clear();
            return None;
        }
        Some(n.0.clone())
    })
}

#[derive(Default)]
pub struct Shared {
    pub doc: RefCell<Option<Rc<RefCell<Doc>>>>,
    pub dl: RefCell<DList>,
    /// URL exibida
    pub shown: RefCell<String>,
    pub scroll: Cell<i32>,
    /// (largura, altura) da vista da pagina
    pub view: Cell<(i32, i32)>,
    pub pend: RefCell<Option<Pend>>,
    pub title_dirty: Cell<bool>,
    pub page_dirty: Cell<bool>,
    /// pushState mudou a URL: atualizar a barra
    pub url_dirty: Cell<bool>,
    pub inbox: RefCell<Vec<Delivery>>,
}

impl Shared {
    pub fn doc(&self) -> Option<Rc<RefCell<Doc>>> {
        self.doc.borrow().clone()
    }
    pub fn url(&self) -> String {
        let s = self.shown.borrow();
        if s.is_empty() {
            "about:blank".into()
        } else {
            s.clone()
        }
    }
    pub fn navigate(&self, p: Pend) {
        *self.pend.borrow_mut() = Some(p);
    }
    pub fn scroll_to(&self, y: i32) {
        let (_, vh) = self.view.get();
        let h = self.dl.try_borrow().map(|d| d.height).unwrap_or(0);
        let maxs = (h - vh).max(0);
        let ny = y.clamp(0, maxs);
        if ny != self.scroll.get() {
            self.scroll.set(ny);
            self.page_dirty.set(true);
        }
    }
    pub fn hit(&self, x: i32, y: i32) -> NodeId {
        let Some(d) = self.doc() else { return NONE };
        let (Ok(d), Ok(dl)) = (d.try_borrow(), self.dl.try_borrow()) else { return NONE };
        layout::layout_hit(&d, &dl, x, y, self.scroll.get())
    }
}

/// O navegador visto pelo JS de uma aba.
pub struct PageHost {
    pub sh: Rc<Shared>,
    pub core: Rc<Core>,
}

impl Host for PageHost {
    fn url(&self) -> String {
        self.sh.url()
    }
    fn set_url(&self, url: &str) {
        *self.sh.shown.borrow_mut() = url.to_string();
        self.sh.url_dirty.set(true);
    }
    fn navigate(&self, url: &str) {
        self.sh.navigate(Pend::get(url));
    }
    fn open_tab(&self, url: &str) {
        self.sh.navigate(Pend { newtab: 1, ..Pend::get(url) });
    }
    fn status(&self, msg: &str) {
        notice(msg);
    }
    fn title_changed(&self) {
        self.sh.title_dirty.set(true);
    }
    fn viewport(&self) -> (i32, i32, i32) {
        let (w, h) = self.sh.view.get();
        (w, h, self.sh.scroll.get())
    }
    fn scroll_to(&self, y: i32) {
        self.sh.scroll_to(y);
    }
    fn hit(&self, x: i32, y: i32) -> NodeId {
        self.sh.hit(x, y)
    }
    fn submit(&self, form: NodeId) {
        let Some(d) = self.sh.doc() else { return };
        let p = match d.try_borrow() {
            Ok(d) => build_submit(&d, &self.sh.url(), form, NONE),
            Err(_) => None,
        };
        if let Some(p) = p {
            self.sh.navigate(p);
        }
    }
    fn cookie(&self, url: &str) -> String {
        self.core.cookie_get(url, &self.sh.url())
    }
    fn set_cookie(&self, url: &str, v: &str) {
        self.core.cookie_set(url, &self.sh.url(), v);
    }
}

pub fn ancestor(d: &Doc, mut n: NodeId, tag: &str) -> NodeId {
    while n != NONE {
        if d.is(n, tag) {
            return n;
        }
        n = d.n(n).parent;
    }
    NONE
}

pub fn is_text_input(d: &Doc, n: NodeId) -> bool {
    if n == NONE {
        return false;
    }
    if d.is(n, "textarea") {
        return true;
    }
    if !d.is(n, "input") {
        return false;
    }
    match d.attr(n, "type") {
        None => true,
        Some(t) => ["text", "search", "email", "url", "password", "tel", "number", ""].iter().any(|x| ieq(t, x)),
    }
}

/// option marcada (clique/JS) ou com o atributo `selected`
pub fn option_selected(d: &Doc, o: NodeId) -> bool {
    let n = d.n(o);
    if n.touched {
        n.checked
    } else {
        n.attr("selected").is_some()
    }
}

/// Monta a navegacao de um envio de formulario.
pub fn build_submit(d: &Doc, page_url: &str, form: NodeId, submitter: NodeId) -> Option<Pend> {
    if form == NONE || !d.valid(form) {
        return None;
    }
    let mut action = d.attr(form, "action");
    if submitter != NONE {
        if let Some(fa) = d.attr(submitter, "formaction") {
            action = Some(fa);
        }
    }
    let target = vela_engine::url::resolve(
        &d.url,
        match action {
            Some(a) if !a.is_empty() => a,
            _ => page_url,
        },
    )?;
    let post = d.attr(form, "method").is_some_and(|m| ieq(m, "post"));
    let mut q = String::new();
    let mut n = d.n(form).first;
    while n != NONE {
        let cur = n;
        n = d.next_in_tree(n, form);
        let node = d.n(cur);
        if node.typ != N_ELEM {
            continue;
        }
        let Some(name) = node.attr("name").filter(|s| !s.is_empty()) else { continue };
        if node.attr("disabled").is_some() {
            continue;
        }
        let val: String = if node.is("input") {
            let t = node.attr("type").unwrap_or("text");
            if ieq(t, "checkbox") || ieq(t, "radio") {
                if !node.is_checked() {
                    continue;
                }
                node.attr("value").unwrap_or("on").to_string()
            } else if ieq(t, "submit") || ieq(t, "image") || ieq(t, "button") {
                if cur != submitter {
                    continue;
                }
                node.attr("value").unwrap_or("").to_string()
            } else if ieq(t, "file") || ieq(t, "reset") {
                continue;
            } else {
                node.value.clone().unwrap_or_else(|| node.attr("value").unwrap_or("").to_string())
            }
        } else if node.is("button") {
            if cur != submitter {
                continue;
            }
            node.attr("value").unwrap_or("").to_string()
        } else if node.is("textarea") {
            node.value.clone().unwrap_or_else(|| d.text_of(cur))
        } else if node.is("select") {
            let mut sel = NONE;
            let mut first = NONE;
            let mut o = node.first;
            while o != NONE {
                if d.is(o, "option") {
                    if first == NONE {
                        first = o;
                    }
                    if option_selected(d, o) {
                        sel = o;
                        break;
                    }
                }
                o = d.next_in_tree(o, cur);
            }
            if sel == NONE {
                sel = first;
            }
            if sel == NONE {
                continue;
            }
            d.attr(sel, "value").map(str::to_string).unwrap_or_else(|| d.text_of(sel))
        } else {
            continue;
        };
        if !q.is_empty() {
            q.push('&');
        }
        url_encode_component(&mut q, name);
        q.push('=');
        url_encode_component(&mut q, &val);
    }
    if post {
        Some(Pend {
            url: target,
            method: "POST".into(),
            body: Some(q.into_bytes()),
            ctype: "application/x-www-form-urlencoded".into(),
            newtab: 0,
        })
    } else {
        let mut t = target;
        if let Some(i) = t.find('#') {
            t.truncate(i);
        }
        if let Some(i) = t.find('?') {
            t.truncate(i);
        }
        Some(Pend::get(&format!("{t}?{q}")))
    }
}
