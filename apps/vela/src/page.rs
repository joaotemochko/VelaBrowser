//! Uma aba e a carga da sua pagina:
//!   HTTP(S) -> parser HTML -> folhas de estilo (todas em paralelo) ->
//!   primeira pintura -> scripts (pre-baixados em paralelo, executados um
//!   por volta do laco, sem travar a interface) -> DOMContentLoaded/load.
//! Imagens e fontes chegam pelo pool de rede; timers no laco.

use crate::core::Core;
use crate::host::{notice, Delivery, PageHost, Pend, Shared};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use vela_engine::css::{self, Sheet};
use vela_engine::dom::{self, Doc, NodeId, NF_IMG_EVENT, NF_SCRIPT_DONE, NF_SHEET_TRIED, NONE, N_ELEM};
use vela_engine::js::{Host, Js};
use vela_engine::layout;
use vela_engine::net::{self, Fetch, Owner, ResourceType, Resp};
use vela_engine::paint::image;
use vela_engine::util::{self, icontains, ieq, istarts, time_ms};

pub const HIST: usize = 32;
const MAX_SHEETS: usize = 128;
const MAX_SCRIPTS: usize = 1024;
const MAX_RUN: u32 = 4096;
pub const HLOG: usize = 500;
pub const START_PAGE: &str = "about:vela";

/// Estado global da janela que as abas usam.
pub struct G {
    pub core: Rc<Core>,
    pub w: i32,
    pub h: i32,
    pub editing: bool,
    pub addr_all: bool,
    pub hlog: Vec<HEntry>,
    pub nav_counter: u32,
    pub page_gen_counter: u32,
    pub win_title: String,
    pub win_title_dirty: bool,
}

pub struct HEntry {
    pub t: u64,
    pub url: String,
    pub title: Option<String>,
}

impl G {
    pub fn view(&self) -> (i32, i32) {
        ((self.w - crate::browser::SCROLLBAR).max(1), (self.h - crate::browser::TOP).max(1))
    }
    pub fn set_title(&mut self, t: &str) {
        if self.win_title != t {
            self.win_title = t.to_string();
            self.win_title_dirty = true;
        }
    }

    // ------------------------------------------- historico de navegacao
    // Gravado cifrado no perfil (chave presa ao TPM/DPAPI deste PC e
    // usuario). Levado para outro PC, nao abre.
    pub fn hlog_save(&self) {
        let mut b = String::new();
        for h in &self.hlog {
            b.push_str(&format!("{}\t{}\t{}\n", h.t, h.url, h.title.as_deref().unwrap_or("")));
        }
        self.core.save("historico", b.as_bytes());
        zero_string(b);
    }
    pub fn hlog_load(&mut self) {
        let Some(d) = self.core.load("historico") else { return };
        let s = String::from_utf8_lossy(&d);
        for line in s.split('\n') {
            if self.hlog.len() >= HLOG {
                break;
            }
            let mut it = line.splitn(3, '\t');
            let (Some(t), Some(u)) = (it.next(), it.next()) else { continue };
            let title = it.next().filter(|x| !x.is_empty()).map(str::to_string);
            self.hlog.push(HEntry { t: t.parse().unwrap_or(0), url: u.to_string(), title });
        }
    }
    pub fn hlog_add(&mut self, url: &str) {
        if !istarts(url, "http://") && !istarts(url, "https://") {
            return;
        }
        if self.hlog.last().is_some_and(|h| h.url == url) {
            return;
        }
        if self.hlog.len() >= HLOG {
            self.hlog.remove(0);
        }
        self.hlog.push(HEntry { t: util::unix_ms() / 1000, url: url.to_string(), title: None });
        self.hlog_save();
    }
    pub fn hlog_clear(&mut self) {
        self.hlog.clear();
        self.hlog_save();
    }
}

/// Apaga o texto antes de liberar (historico e sessao sao privados).
pub fn zero_string(s: String) {
    let mut v = s.into_bytes();
    zeroize::Zeroize::zeroize(&mut v);
}

struct SheetEntry {
    url: String,
    sheet: Option<Rc<Sheet>>,
    /// 0 chegando, 1 ok, 2 falhou
    state: u8,
}

#[derive(Default)]
struct ScriptReq {
    ready: bool,
    resp: Option<Resp>,
}

#[derive(Default)]
struct ScState {
    active: bool,
    loaded: bool,
    count: u32,
    cur: NodeId,
    pre: HashMap<String, ScriptReq>,
}

pub struct Tab {
    pub id: u32,
    pub sh: Rc<Shared>,
    pub js: Option<Js>,
    pub images: image::SetRef,
    owner: Owner,
    pub addr: String,
    /// cursor (indice em bytes, sempre numa fronteira de caractere)
    pub addr_cur: usize,
    pub hist: Vec<String>,
    page_gen: u32,
    nav_seq: u32,
    sheets: Vec<SheetEntry>,
    css_pending: i32,
    sc: ScState,
    queued: NodeId,
    /// HTML a caminho
    pub page_req: bool,
    pub waiting_css: bool,
    css_wait_since: u64,
    nav_t0: u64,
    pub title: String,
    /// aberta em segundo plano: carrega ao ativar
    pub lazy_url: String,
    pub discarded: bool,
    pending_scroll: i32,
    styled: (u64, i32, i32),
    pub need_layout: bool,
    pub last_layout: u64,
    pub layout_cost: u64,
    img_events_seen: u32,
    pub last_tick: u64,
}

fn media_ok(d: &Doc, n: NodeId) -> bool {
    d.attr(n, "media").is_none_or(css::media_ok)
}

/// 1 = classico, 2 = modulo, 0 = nao e JS (JSON, templates...)
fn js_kind(d: &Doc, s: NodeId) -> u8 {
    let Some(t) = d.attr(s, "type").filter(|t| !t.is_empty()) else { return 1 };
    if ieq(t, "module") {
        return 2;
    }
    let js = [
        "text/javascript",
        "application/javascript",
        "application/x-javascript",
        "text/ecmascript",
        "application/ecmascript",
        "text/jscript",
    ];
    js.iter().any(|x| ieq(t, x)) as u8
}

fn link_sheet_url(d: &Doc, x: NodeId) -> Option<String> {
    if !d.is(x, "link") {
        return None;
    }
    let rel = d.attr(x, "rel")?;
    let href = d.attr(x, "href")?;
    if !icontains(rel, "stylesheet") || icontains(rel, "alternate") || !media_ok(d, x) || d.attr(x, "disabled").is_some() {
        return None;
    }
    vela_engine::url::resolve(&d.url, href)
}

fn script_url(d: &Doc, s: NodeId) -> Option<String> {
    let src = d.attr(s, "src").filter(|s| !s.is_empty())?;
    let kind = js_kind(d, s);
    if kind == 0 || d.attr(s, "type").is_some_and(|t| ieq(t, "importmap")) {
        return None;
    }
    if kind == 1 && d.attr(s, "nomodule").is_some() {
        return None;
    }
    vela_engine::url::resolve(&d.url, src)
}

fn esc_html(b: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '<' => b.push_str("&lt;"),
            '>' => b.push_str("&gt;"),
            '&' => b.push_str("&amp;"),
            '"' => b.push_str("&quot;"),
            _ => b.push(c),
        }
    }
}

fn error_html(url: &str, msg: &str) -> String {
    let mut b = String::from(
        "<html><head><title>Erro</title></head><body style=\"font-family:sans-serif;margin:0;background:#f6f6f8\">\
         <div style=\"max-width:640px;margin:60px auto;padding:28px 32px;background:white;border:1px solid #e2e2e7;border-radius:12px\">\
         <h1 style=\"font-size:26px;color:#d93025;margin:0 0 12px\">Não foi possível abrir a página</h1><p style=\"color:#333;font-size:16px\">",
    );
    esc_html(&mut b, msg);
    b.push_str("</p><p style=\"color:#888;font-size:13px;word-break:break-all\">");
    esc_html(&mut b, url);
    b.push_str("</p></div></body></html>");
    b
}

fn charset_latin1(ctype: &str, body: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&body[..body.len().min(2047)]);
    let cs = match util::ifind(ctype, "charset=") {
        Some(i) => ctype[i + 8..].to_string(),
        None => match util::ifind(&head, "charset=") {
            Some(i) => head[i + 8..].to_string(),
            None => return false,
        },
    };
    let cs = cs.trim_start_matches(['"', '\'', ' ']);
    istarts(cs, "iso-8859") || istarts(cs, "windows-125") || istarts(cs, "latin1") || istarts(cs, "us-ascii")
}

/// data UTC (o Vela nao carrega base de fusos)
fn fmt_time(t: u64) -> String {
    let days = (t / 86400) as i64;
    let rem = t % 86400;
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{d:02}/{m:02}/{y} {:02}:{:02} UTC", rem / 3600, rem % 3600 / 60)
}

impl Tab {
    pub fn new(id: u32) -> Tab {
        let images = image::set_new();
        let owner = Owner(id as usize);
        images.borrow_mut().owner = Some(owner);
        Tab {
            id,
            sh: Rc::new(Shared::default()),
            js: None,
            images,
            owner,
            addr: String::new(),
            addr_cur: 0,
            hist: Vec::new(),
            page_gen: 0,
            nav_seq: 0,
            sheets: Vec::new(),
            css_pending: 0,
            sc: ScState::default(),
            queued: NONE,
            page_req: false,
            waiting_css: false,
            css_wait_since: 0,
            nav_t0: 0,
            title: "Nova aba".into(),
            lazy_url: String::new(),
            discarded: false,
            pending_scroll: -1,
            styled: (0, 0, 0),
            need_layout: false,
            last_layout: 0,
            layout_cost: 0,
            img_events_seen: 0,
            last_tick: 0,
        }
    }

    pub fn doc(&self) -> Option<Rc<RefCell<Doc>>> {
        self.sh.doc()
    }
    pub fn shown(&self) -> String {
        self.sh.shown.borrow().clone()
    }
    pub fn has_doc(&self) -> bool {
        self.sh.doc.borrow().is_some()
    }
    pub fn scroll(&self) -> i32 {
        self.sh.scroll.get()
    }
    /// scripts ou folhas ainda chegando
    pub fn busy(&self) -> bool {
        self.waiting_css || self.css_pending > 0 || self.sc.active || self.page_req || self.sh.pend.borrow().is_some()
    }
    pub fn scripts_active(&self) -> bool {
        self.sc.active
    }
    pub fn css_pending(&self) -> bool {
        self.css_pending > 0
    }
    pub fn doc_title(&self) -> String {
        self.doc().map(|d| d.borrow().title.clone()).unwrap_or_default()
    }

    pub fn set_url(&mut self, g: &G, u: &str) {
        *self.sh.shown.borrow_mut() = u.to_string();
        if !g.editing {
            self.addr = u.to_string();
            self.addr_cur = self.addr.len();
        }
    }

    fn set_doc(&mut self, d: Doc) {
        *self.sh.doc.borrow_mut() = Some(Rc::new(RefCell::new(d)));
    }

    /// Titulo da aba (e o da janela, o historico).
    pub fn title_changed(&mut self, g: &mut G) {
        let dt = self.doc_title();
        let shown = self.shown();
        self.title = if !dt.is_empty() {
            dt.clone()
        } else if !shown.is_empty() {
            shown.clone()
        } else {
            "Nova aba".into()
        };
        g.set_title(&if dt.is_empty() { "Vela".to_string() } else { format!("{dt} - Vela") });
        if !dt.is_empty() {
            if let Some(h) = g.hlog.last_mut() {
                if h.url == shown && h.title.is_none() {
                    h.title = Some(dt);
                    g.hlog_save();
                }
            }
        }
    }

    // ------------------------------------------------------------ pagina
    /// Libera a pagina atual (a aba precisa estar ativa: mexe nas imagens dela).
    pub fn teardown(&mut self, g: &mut G) {
        self.sc = ScState::default();
        self.queued = NONE;
        self.js = None; // o runtime antes do DOM
        *self.sh.doc.borrow_mut() = None;
        self.styled = (0, 0, 0);
        css::cascade::forget_doc();
        self.sheets.clear();
        self.css_pending = 0;
        image::reset();
        self.img_events_seen = image::finished();
        self.sh.dl.borrow_mut().clear();
        self.sh.scroll.set(0);
        self.sh.page_dirty.set(true);
        self.waiting_css = false;
        g.page_gen_counter += 1;
        self.page_gen = g.page_gen_counter;
    }

    /// Libera a pagina de uma aba em segundo plano (descarte por memoria).
    pub fn free_page(&mut self) {
        self.js = None;
        *self.sh.doc.borrow_mut() = None;
        self.images = image::set_new();
        self.images.borrow_mut().owner = Some(self.owner);
        self.sheets.clear();
        self.css_pending = 0;
        self.sc = ScState::default();
        self.queued = NONE;
        self.sh.inbox.borrow_mut().clear();
        self.sh.dl.borrow_mut().clear();
        self.page_req = false;
        self.waiting_css = false;
        self.styled = (0, 0, 0);
    }

    /// Estilo (so quando algo que o afeta mudou) e layout.
    pub fn relayout(&mut self, g: &G) {
        let Some(d) = self.doc() else { return };
        let (vw, vh) = g.view();
        self.sh.view.set((vw, vh));
        css::set_viewport(vw, vh); // <link media> e @media veem a largura real
        let t0 = time_ms();
        let changed = self.sync_styles(&d);
        let t1 = time_ms();
        let (t2, nn, ni);
        {
            let mut dd = d.borrow_mut();
            if changed || dd.dirty || self.styled != (dd.uid, vw, vh) {
                css::style_doc(&mut dd, vw, vh);
                self.styled = (dd.uid, vw, vh);
            }
            t2 = time_ms();
            scan_images(&mut dd);
            let mut dl = self.sh.dl.borrow_mut();
            layout::layout_doc(&mut dd, &mut dl, vw, vh);
            dd.dirty = false;
            nn = dd.nnodes();
            ni = dl.it.len();
        }
        let t3 = time_ms();
        if t3 - t0 > 50 {
            println!("[vela] relayout: folhas {} ms, estilo {} ms, layout {} ms ({nn} nodos, {ni} itens)", t1 - t0, t2 - t1, t3 - t2);
        }
        self.need_layout = false;
        self.last_layout = t3;
        self.layout_cost = t3 - t0;
        self.sh.page_dirty.set(true);
        self.sh.scroll_to(self.sh.scroll.get());
    }

    // ---- folhas de estilo: cada <link> vai para o pool assim que aparece;
    // aqui so se juntam as prontas, na ordem do documento. `page_gen` muda
    // quando uma pagina nova assume: entregas atrasadas sao descartadas.
    fn request_styles(&mut self, d: &Rc<RefCell<Doc>>) {
        let mut reqs = Vec::new();
        {
            let mut dd = d.borrow_mut();
            let root = dd.root;
            let mut x = root;
            while x != NONE {
                let cur = x;
                x = dd.next_in_tree(x, root);
                let n = dd.n(cur);
                if n.typ != N_ELEM || n.flags & NF_SHEET_TRIED != 0 || !n.is("link") {
                    continue;
                }
                let Some(u) = link_sheet_url(&dd, cur) else { continue };
                dd.nm(cur).flags |= NF_SHEET_TRIED;
                if self.sheets.iter().any(|e| e.url == u) || self.sheets.len() >= MAX_SHEETS {
                    continue;
                }
                self.sheets.push(SheetEntry { url: u.clone(), sheet: None, state: 0 });
                reqs.push((self.sheets.len() - 1, u));
            }
        }
        let top = self.shown();
        for (idx, u) in reqs {
            self.css_pending += 1;
            let w = Rc::downgrade(&self.sh);
            let gen = self.page_gen;
            net::fetch(
                Fetch::get(&u, Some(&top), ResourceType::Stylesheet),
                true,
                Some(self.owner),
                |r| r,
                move |r| {
                    if let Some(sh) = w.upgrade() {
                        sh.inbox.borrow_mut().push(Delivery::Sheet { gen, idx, resp: r });
                    }
                },
            );
        }
    }

    /// Lista de folhas do documento; true se mudou.
    fn sync_styles(&mut self, d: &Rc<RefCell<Doc>>) -> bool {
        self.request_styles(d);
        let mut list: Vec<Rc<Sheet>> = Vec::new();
        let mut dd = d.borrow_mut();
        let root = dd.root;
        let base = dd.url.clone();
        let mut x = root;
        while x != NONE && list.len() < 256 {
            let cur = x;
            x = dd.next_in_tree(x, root);
            if dd.typ(cur) != N_ELEM {
                continue;
            }
            if dd.is(cur, "style") {
                if !media_ok(&dd, cur) {
                    continue;
                }
                let text = dd.text_of(cur);
                let h = util::hash_str(text.as_bytes()) | 1;
                if dd.n(cur).sheet.is_none() || dd.n(cur).sheet_hash != h {
                    let sh = Rc::new(css::parse_sheet(&text, 1));
                    sh.set_base(&base);
                    let n = dd.nm(cur);
                    n.sheet = Some(sh);
                    n.sheet_hash = h;
                }
                if let Some(s) = dd.n(cur).sheet.clone() {
                    list.push(s);
                }
            } else if dd.is(cur, "link") {
                let Some(u) = link_sheet_url(&dd, cur) else { continue };
                if let Some(sh) = self.sheets.iter().find(|e| e.state == 1 && e.url == u).and_then(|e| e.sheet.clone()) {
                    if !list.iter().any(|x| Rc::ptr_eq(x, &sh)) {
                        list.push(sh);
                    }
                }
            }
        }
        let same = dd.sheets.len() == list.len() && dd.sheets.iter().zip(&list).all(|(a, b)| Rc::ptr_eq(a, b));
        if !same {
            dd.sheets = list;
            dd.sheets_gen += 1;
        }
        !same
    }

    // ---- scripts: todos pedidos de uma vez quando o HTML chega; executados
    // na ordem do documento, um por volta do laco, conforme ficam prontos.
    /// false = sem vaga
    fn script_request(&mut self, u: &str) -> bool {
        if self.sc.pre.contains_key(u) {
            return true;
        }
        if self.sc.pre.len() >= MAX_SCRIPTS {
            return false;
        }
        self.sc.pre.insert(u.to_string(), ScriptReq::default());
        let w = Rc::downgrade(&self.sh);
        let gen = self.page_gen;
        let url = u.to_string();
        let top = self.shown();
        net::fetch(
            Fetch::get(u, Some(&top), ResourceType::Script),
            true,
            Some(self.owner),
            |r| r,
            move |r| {
                if let Some(sh) = w.upgrade() {
                    sh.inbox.borrow_mut().push(Delivery::Script { gen, url, resp: r });
                }
            },
        );
        true
    }

    fn scripts_prefetch(&mut self) {
        let Some(d) = self.doc() else { return };
        let urls: Vec<String> = {
            let dd = d.borrow();
            let mut v = Vec::new();
            let mut x = dd.root;
            while x != NONE {
                if dd.is(x, "script") && dd.n(x).flags & NF_SCRIPT_DONE == 0 {
                    if let Some(u) = script_url(&dd, x) {
                        v.push(u);
                    }
                }
                x = dd.next_in_tree(x, dd.root);
            }
            v
        };
        for u in urls {
            self.script_request(&u);
        }
    }

    /// false = o script ainda esta chegando (tente depois)
    fn run_one_script(&mut self, s: NodeId, idx: u32) -> bool {
        let Some(d) = self.doc() else { return true };
        let (importmap, kind, nomodule, src, page_url) = {
            let dd = d.borrow();
            if !dd.valid(s) {
                return true;
            }
            (
                dd.attr(s, "type").is_some_and(|t| ieq(t, "importmap")),
                js_kind(&dd, s),
                dd.attr(s, "nomodule").is_some(),
                dd.attr(s, "src").unwrap_or("").to_string(),
                self.sh.url(),
            )
        };
        let done = |d: &Rc<RefCell<Doc>>| d.borrow_mut().nm(s).flags |= NF_SCRIPT_DONE;
        if importmap {
            done(&d);
            let text = d.borrow().text_of(s);
            if let (Some(js), false) = (&self.js, text.is_empty()) {
                js.set_importmap(&text);
            }
            return true;
        }
        if kind == 0 || (kind == 1 && nomodule) {
            done(&d);
            return true;
        }
        if istarts(&src, "data:") {
            // <script src="data:..."> roda como inline
            done(&d);
            if let Some(js) = &self.js {
                match util::data_url(&src) {
                    Some((_, b)) => {
                        let code = String::from_utf8_lossy(&b);
                        if kind == 2 {
                            js.run_module(&code, &src, s)
                        } else {
                            js.run_script(&code, "data:", s)
                        }
                        js.fire(s, "load");
                    }
                    None => js.fire(s, "error"),
                }
            }
            return true;
        }
        if !src.is_empty() {
            let Some(u) = script_url(&d.borrow(), s) else {
                done(&d);
                return true;
            };
            let slot = self.script_request(&u);
            if slot && !self.sc.pre.get(&u).is_some_and(|q| q.ready) {
                return false;
            }
            done(&d);
            let resp = if slot { self.sc.pre.get(&u).and_then(|q| q.resp.clone()) } else { None };
            let Some(js) = &self.js else { return true };
            match resp {
                Some(r) if r.ok() && r.status == 200 => {
                    let t0 = time_ms();
                    let code = r.text();
                    if kind == 2 {
                        js.run_module(&code, &r.url, s)
                    } else {
                        js.run_script(&code, &u, s)
                    }
                    println!("[vela] script {u}: {} ms", time_ms() - t0);
                    js.fire(s, "load");
                }
                r => {
                    let (st, err) = r.map(|r| (r.status, r.err)).unwrap_or((0, "-".into()));
                    println!("[vela] script falhou: {u} ({}, HTTP {st}, {err})", if slot { "baixado" } else { "sem vaga" });
                    js.fire(s, "error");
                }
            }
            return true;
        }
        done(&d);
        let text = d.borrow().text_of(s);
        if let (Some(js), false) = (&self.js, text.is_empty()) {
            if kind == 2 {
                js.run_module(&text, &format!("{page_url}#modulo-{idx}"), s)
            } else {
                js.run_script(&text, "inline", s)
            }
        }
        true
    }

    fn meta_refresh(&mut self) {
        let Some(d) = self.doc() else { return };
        let dd = d.borrow();
        let mut n = dd.root;
        while n != NONE && self.sh.pend.borrow().is_none() {
            let cur = n;
            n = dd.next_in_tree(n, dd.root);
            if !dd.is(cur, "meta") {
                continue;
            }
            let (Some(he), Some(c)) = (dd.attr(cur, "http-equiv"), dd.attr(cur, "content")) else { continue };
            if !ieq(he, "refresh") || util::atoi(c) > 5 {
                continue;
            }
            if let Some(i) = util::ifind(c, "url=") {
                let t = c[i + 4..].trim_start_matches(['\'', '"', ' ']).trim_end_matches(['\'', '"']);
                if let Some(out) = vela_engine::url::resolve(&dd.url, t) {
                    self.sh.navigate(Pend::get(&out));
                }
            }
        }
    }

    /// Executa o proximo script pronto; false quando a fase de scripts acabou.
    pub fn script_step(&mut self, g: &mut G) -> bool {
        if !self.sc.active || self.sh.pend.borrow().is_some() {
            return false;
        }
        let Some(d) = self.doc() else { return false };
        {
            let dd = d.borrow();
            let mut c = self.sc.cur;
            while c != NONE {
                match dd.get(c) {
                    Some(n) if n.is("script") && n.flags & NF_SCRIPT_DONE == 0 => break,
                    Some(_) => c = dd.next_in_tree(c, dd.root),
                    None => c = NONE,
                }
            }
            self.sc.cur = c;
        }
        if self.sc.cur != NONE && self.sc.count < MAX_RUN {
            let n = self.sc.cur;
            if !self.run_one_script(n, self.sc.count + 1) {
                return true; // ainda chegando
            }
            self.sc.count += 1;
            let dd = d.borrow();
            let mut a = n;
            let mut ok = false;
            while a != NONE && dd.valid(a) {
                if a == dd.root {
                    ok = true;
                    break;
                }
                a = dd.n(a).parent;
            }
            self.sc.cur = if ok { dd.next_in_tree(n, dd.root) } else { dd.root }; // removido: recomeca
            return true;
        }
        if self.queued == NONE {
            self.queued = self.js.as_ref().map(|j| j.next_script()).unwrap_or(NONE);
        }
        if self.queued != NONE {
            if self.run_one_script(self.queued, self.sc.count + 1) {
                self.queued = NONE;
                self.sc.count += 1;
            }
            return true;
        }
        if !self.sc.loaded {
            self.sc.loaded = true;
            if let Some(js) = &self.js {
                js.fire_loaded();
            }
            self.title_changed(g);
            self.meta_refresh();
            return true;
        }
        self.sc.active = false;
        false
    }

    /// scripts inseridos depois da carga (timers, cliques)
    pub fn run_queued_scripts(&mut self) {
        if self.sc.active {
            return;
        }
        if self.queued == NONE {
            self.queued = self.js.as_ref().map(|j| j.next_script()).unwrap_or(NONE);
        }
        if self.queued != NONE {
            self.sc.count += 1;
            if self.run_one_script(self.queued, self.sc.count) {
                self.queued = NONE;
            }
        }
    }

    /// pede todas as <img> ja no HTML (decodificadas pelos workers)
    fn request_images(&mut self) {
        let Some(d) = self.doc() else { return };
        let mut dd = d.borrow_mut();
        let root = dd.root;
        let mut n = root;
        while n != NONE {
            let cur = n;
            n = dd.next_in_tree(n, root);
            if !dd.is(cur, "img") || dd.n(cur).img.is_some() {
                continue;
            }
            let src = match dd.attr(cur, "src") {
                Some(s) if !s.is_empty() && !istarts(s, "data:") => Some(s),
                _ => dd.attr(cur, "data-src"),
            };
            let Some(src) = src.filter(|s| !s.is_empty()) else { continue };
            if let Some(u) = vela_engine::url::resolve(&dd.url, src) {
                let im = image::get(&u);
                dd.nm(cur).img = im;
            }
        }
    }

    fn scroll_to_fragment(&self, frag: &str) {
        if frag.is_empty() {
            return;
        }
        let Some(d) = self.doc() else { return };
        let y = {
            let dd = d.borrow();
            let mut t = dd.by_id(dd.root, frag);
            if t == NONE {
                let mut n = dd.root;
                while n != NONE {
                    if dd.is(n, "a") && dd.attr(n, "name") == Some(frag) {
                        t = n;
                        break;
                    }
                    n = dd.next_in_tree(n, dd.root);
                }
            }
            if t != NONE && dd.n(t).cs.is_some() {
                Some(dd.n(t).by)
            } else {
                None
            }
        };
        if let Some(y) = y {
            self.sh.scroll_to(y);
        }
    }

    /// primeira pintura: folhas prontas (ou demorando demais)
    pub fn first_paint(&mut self, g: &G) {
        self.waiting_css = false;
        self.relayout(g);
        let shown = self.shown();
        if let Some(i) = shown.find('#') {
            self.scroll_to_fragment(&shown[i + 1..]);
        }
        if self.pending_scroll >= 0 {
            self.sh.scroll_to(self.pending_scroll);
            self.pending_scroll = -1;
        }
        println!("[vela] primeira pintura de {shown} em {} ms", time_ms() - self.nav_t0);
        if self.js.is_some() {
            self.sc.active = true;
            self.sc.cur = self.doc().map(|d| d.borrow().root).unwrap_or(NONE);
        }
    }

    /// <img>: dispara load/error quando a imagem termina
    pub fn image_events(&mut self) {
        let f = image::finished();
        if f == self.img_events_seen || self.js.is_none() {
            return;
        }
        self.img_events_seen = f;
        let Some(d) = self.doc() else { return };
        let mut ev = Vec::new();
        {
            let mut dd = d.borrow_mut();
            let root = dd.root;
            let mut n = root;
            while n != NONE {
                let cur = n;
                n = dd.next_in_tree(n, root);
                let node = dd.n(cur);
                if node.typ != N_ELEM || node.flags & NF_IMG_EVENT != 0 {
                    continue;
                }
                let Some(st) = node.img.as_ref().map(|i| i.state.get()) else { continue };
                if st == 0 {
                    continue;
                }
                dd.nm(cur).flags |= NF_IMG_EVENT;
                ev.push((cur, st == 1));
            }
        }
        if let Some(js) = &self.js {
            for (n, ok) in ev {
                js.fire(n, if ok { "load" } else { "error" });
            }
        }
    }

    fn start_js(&mut self, g: &G) {
        let Some(d) = self.doc() else { return };
        let host: Rc<dyn Host> = Rc::new(PageHost { sh: self.sh.clone(), core: g.core.clone() });
        self.js = Js::new(d, host);
    }

    fn html_done(&mut self, g: &mut G, nav: u32, req_url: String, r: Resp) {
        if nav != self.nav_seq {
            return; // superada
        }
        self.page_req = false;
        self.teardown(g);
        if !r.ok() {
            self.set_url(g, &req_url);
            self.set_doc(dom::parse_html(&error_html(&req_url, &r.err), &req_url));
            self.relayout(g);
            self.title_changed(g);
            return;
        }
        let hash = req_url.find('#').map(|i| &req_url[i..]).unwrap_or("");
        let fin = format!("{}{hash}", r.url);
        self.set_url(g, &fin);
        g.hlog_add(&fin);
        {
            let mut s = self.images.borrow_mut();
            s.top = fin.clone();
            s.owner = Some(self.owner);
        }
        let head = &r.body[..r.body.len().min(512)];
        let is_html = icontains(&r.ctype, "html") || (r.ctype.is_empty() && head.contains(&b'<'));
        let doc = if !is_html {
            let ct = r.ctype.to_ascii_lowercase();
            let mut b = String::new();
            if ct.starts_with("image/") {
                b.push_str("<html><body style=\"margin:0;background:#202124;text-align:center\"><img style=\"max-width:100%\" src=\"");
                esc_html(&mut b, &r.url);
                b.push_str("\"></body></html>");
            } else if ct.starts_with("text/") || ct.contains("json") || ct.contains("javascript") || ct.contains("xml") {
                b.push_str("<html><body><pre style=\"white-space:pre-wrap;font-size:14px\">");
                esc_html(&mut b, &r.text());
                b.push_str("</pre></body></html>");
            } else {
                let m = format!(
                    "O Vela não sabe exibir este tipo de arquivo ({}).",
                    if r.ctype.is_empty() { "desconhecido" } else { &r.ctype }
                );
                self.set_doc(dom::parse_html(&error_html(&r.url, &m), &r.url));
                self.relayout(g);
                self.title_changed(g);
                return;
            }
            dom::parse_html(&b, &r.url)
        } else {
            let src = util::decode_text(&r.body, charset_latin1(&r.ctype, &r.body));
            dom::parse_html(&src, &r.url)
        };
        self.set_doc(doc);
        self.title_changed(g);
        // tudo de uma vez: folhas, scripts e imagens chegam em paralelo
        if let Some(d) = self.doc() {
            self.request_styles(&d);
        }
        if is_html {
            self.start_js(g);
            self.scripts_prefetch();
        }
        self.request_images();
        if self.css_pending > 0 {
            self.waiting_css = true;
            self.css_wait_since = time_ms();
        } else {
            self.first_paint(g);
        }
    }

    /// Entregas da rede (so na aba ativa). true se chegou algo.
    pub fn process_inbox(&mut self, g: &mut G) -> bool {
        let got = std::mem::take(&mut *self.sh.inbox.borrow_mut());
        let any = !got.is_empty();
        for dlv in got {
            match dlv {
                Delivery::Html { nav, url, resp } => self.html_done(g, nav, url, resp),
                Delivery::Sheet { gen, idx, resp } => {
                    if gen != self.page_gen || idx >= self.sheets.len() {
                        continue;
                    }
                    let e = &mut self.sheets[idx];
                    match resp {
                        Some(r) if r.status == 200 && r.body.len() < 4 << 20 => {
                            let sh = Rc::new(css::parse_sheet(&r.text(), 1));
                            sh.set_base(&r.url);
                            e.sheet = Some(sh);
                            e.state = 1;
                        }
                        _ => e.state = 2,
                    }
                    self.css_pending -= 1;
                    if let Some(d) = self.doc() {
                        d.borrow_mut().dirty = true;
                    }
                }
                Delivery::Script { gen, url, resp } => {
                    if gen != self.page_gen {
                        continue;
                    }
                    let q = self.sc.pre.entry(url).or_default();
                    q.ready = true;
                    q.resp = resp;
                }
            }
        }
        any
    }

    pub fn waiting_css_expired(&self) -> bool {
        self.waiting_css && self.has_doc() && (self.css_pending <= 0 || time_ms() - self.css_wait_since > 5000)
    }

    // ------------------------------------------------- paginas internas
    fn internal_page(&mut self, g: &mut G, url: &str) -> bool {
        if !istarts(url, "vela:") {
            return false;
        }
        let mut url = url.to_string();
        if url == "vela:limpar-historico" {
            g.hlog_clear();
            url = "vela:historico".into();
        }
        let css = "<style>body{font-family:sans-serif;margin:0;background:#f6f6f8;color:#1c1c1e}\
            .c{max-width:860px;margin:36px auto;padding:24px 32px;background:white;border:1px solid #e2e2e7;border-radius:12px}\
            h1{font-size:24px;margin:0 0 6px}p.s{color:#6e6e73;margin:0 0 18px}a{color:#1a73e8;text-decoration:none}\
            li{margin:6px 0;list-style:none}span.t{color:#8e8e93;font-size:12px;display:inline-block;width:170px}\
            td{padding:6px 12px 6px 0;vertical-align:top}td.k{color:#6e6e73;width:220px}</style>";
        let mut b = String::from("<html><head><title>");
        if url == "vela:historico" {
            b.push_str("Histórico</title>");
            b.push_str(css);
            b.push_str(
                "</head><body><div class=\"c\"><h1>Histórico</h1><p class=\"s\">Guardado cifrado neste PC (preso ao TPM/DPAPI). \
                 Copiado para outro PC, não abre. <a href=\"vela:limpar-historico\">Limpar histórico</a></p><ul style=\"padding:0\">",
            );
            if g.hlog.is_empty() {
                b.push_str("<li>Nenhuma página visitada ainda.</li>");
            }
            for h in g.hlog.iter().rev() {
                b.push_str("<li><span class=\"t\">");
                b.push_str(&fmt_time(h.t));
                b.push_str("</span><a href=\"");
                esc_html(&mut b, &h.url);
                b.push_str("\">");
                esc_html(&mut b, h.title.as_deref().unwrap_or(&h.url));
                b.push_str("</a></li>");
            }
            b.push_str("</ul></div></body></html>");
        } else if url == "vela:sobre" {
            b.push_str("Sobre o Vela</title>");
            b.push_str(css);
            b.push_str("</head><body><div class=\"c\"><h1>Vela</h1><p class=\"s\">Navegador com bloqueio de rastreadores e cookies de sessão protegidos.</p><table>");
            let blocked = g.core.client.blocked.load(std::sync::atomic::Ordering::Relaxed);
            b.push_str(&format!("<tr><td class=\"k\">Rastreadores bloqueados</td><td>{blocked} nesta sessão</td></tr>"));
            let st = match g.core.status {
                crate::core::INIT_OK => "perfil deste PC aberto (chave presa ao TPM/DPAPI)",
                crate::core::INIT_FOREIGN_LOCKED => "o perfil encontrado era de OUTRO PC ou usuário e foi bloqueado; este é um perfil novo",
                crate::core::INIT_MEMORY_ONLY => "cofre do sistema indisponível: sessão só em memória",
                _ => "sessão privada (nada é gravado)",
            };
            b.push_str("<tr><td class=\"k\">Perfil</td><td>");
            esc_html(&mut b, st);
            b.push_str("</td></tr>");
            if let Some(p) = g.core.profile_path() {
                b.push_str("<tr><td class=\"k\">Pasta do perfil</td><td>");
                esc_html(&mut b, &p.display().to_string());
                b.push_str("</td></tr>");
            }
            b.push_str(&format!(
                "<tr><td class=\"k\">JavaScript</td><td>{}</td></tr>",
                if vela_engine::js::AVAILABLE { "QuickJS" } else { "desligado (compilado sem QuickJS)" }
            ));
            b.push_str(
                "<tr><td class=\"k\">Cookies de login</td><td>só em memória, exceto sites \"manter conectado\"</td></tr>\
                 <tr><td class=\"k\">Atalhos</td><td>Ctrl+L endereço, Ctrl+T aba nova, Ctrl+W fechar aba, F5 recarregar, Alt+← voltar</td></tr>\
                 <tr><td class=\"k\">Páginas</td><td><a href=\"vela:historico\">vela:historico</a></td></tr></table></div></body></html>",
            );
        } else {
            return false;
        }
        self.page_req = false;
        self.teardown(g);
        self.set_url(g, &url);
        self.set_doc(dom::parse_html(&b, &url));
        self.relayout(g);
        self.title_changed(g);
        true
    }

    /// Navega esta aba (ativa).
    pub fn load(&mut self, g: &mut G, target: &str, method: &str, body: Option<Vec<u8>>, ctype: &str, push: bool) {
        g.editing = false;
        let mut url = target.to_string();
        if let Some(c) = vela_shield::clean_url(&url) {
            url = c; // tira utm_*, fbclid, gclid...
        }
        let shown = self.shown();
        // mesmo documento, so muda o fragmento
        if let Some(h) = url.find('#') {
            if self.has_doc()
                && body.is_none()
                && shown.len() >= h
                && shown.as_bytes()[..h] == url.as_bytes()[..h]
                && (shown.len() == h || shown.as_bytes()[h] == b'#')
            {
                self.set_url(g, &url);
                self.scroll_to_fragment(&url[h + 1..]);
                return;
            }
        }
        if push && !shown.is_empty() && shown != url {
            if self.hist.len() >= HIST {
                self.hist.remove(0);
            }
            self.hist.push(shown);
        }
        // o que estava na fila para a pagina anterior nao precisa mais ser baixado
        self.owner.cancel();
        g.nav_counter += 1;
        self.nav_seq = g.nav_counter;
        self.nav_t0 = time_ms();
        self.sh.inbox.borrow_mut().retain(|d| !matches!(d, Delivery::Html { .. }));
        if url == START_PAGE || url == "about:blank" {
            self.page_req = false;
            self.teardown(g);
            self.sh.shown.borrow_mut().clear();
            self.addr.clear();
            self.addr_cur = 0;
            self.title = "Nova aba".into();
            g.set_title("Vela");
            return;
        }
        if self.internal_page(g, &url) {
            return;
        }
        self.set_url(g, &url);
        let nav = self.nav_seq;
        let w = Rc::downgrade(&self.sh);
        let f = Fetch {
            url: url.clone(),
            method: if method == "POST" { "POST".into() } else { "GET".into() },
            ctype: body.as_ref().map(|_| {
                if ctype == "multipart/form-data" {
                    ctype.to_string()
                } else {
                    "application/x-www-form-urlencoded".into()
                }
            }),
            body,
            top: None,
            rtype: ResourceType::Document,
        };
        self.page_req = true;
        // a pagina em si nao e cancelada pela fila
        net::fetch(
            f,
            true,
            None,
            |r| r,
            move |r| {
                if let Some(sh) = w.upgrade() {
                    let resp = r.unwrap_or_else(|| Resp { url: url.clone(), err: "cancelado".into(), ..Default::default() });
                    sh.inbox.borrow_mut().push(Delivery::Html { nav, url, resp });
                }
            },
        );
    }

    pub fn go_back(&mut self, g: &mut G) {
        if let Some(u) = self.hist.pop() {
            self.load(g, &u, "GET", None, "", false);
        }
    }

    /// reabre a pagina (aba descartada), voltando a rolagem depois
    pub fn reload_restoring(&mut self, g: &mut G) {
        let u = self.shown();
        if u.is_empty() {
            return;
        }
        self.pending_scroll = self.scroll();
        self.teardown(g);
        self.load(g, &u, "GET", None, "", false);
    }
}

/// <svg> inline e <img>/<input type=image> ainda sem imagem.
fn scan_images(d: &mut Doc) {
    let root = d.root;
    let mut n = root;
    while n != NONE {
        let cur = n;
        n = d.next_in_tree(n, root);
        let node = d.n(cur);
        if node.typ != N_ELEM || node.img.is_some() || node.cs.is_none() {
            continue;
        }
        if node.is("svg") {
            // SVG inline: serializa e rasteriza (cor atual para currentColor)
            let color = node.cs.as_ref().map(|s| s.color & 0xFFFFFF).unwrap_or(0);
            let mut s = String::new();
            image::svg_serialize(d, cur, &mut s);
            if !s.is_empty() {
                let key = format!("svg:{}:{}:{:06x}:{:08x}", d.uid, cur, color, util::hash_str(s.as_bytes()));
                let im = image::svg_inline(&key, s, color);
                d.nm(cur).img = im;
            }
            continue;
        }
        let is_img = node.is("img") || (node.is("input") && node.attr("type").is_some_and(|t| ieq(t, "image")));
        if !is_img {
            continue;
        }
        let mut src = match node.attr("src") {
            Some(s) if !s.is_empty() && !istarts(s, "data:") => Some(s.to_string()),
            Some(s) if !s.is_empty() && node.attr("data-src").is_none() => Some(s.to_string()),
            _ => node.attr("data-src").map(str::to_string),
        };
        if src.as_deref().is_none_or(str::is_empty) {
            // srcset: primeira candidata
            if let Some(ss) = node.attr("srcset").or(node.attr("data-srcset")) {
                let first: String = ss.trim_start().chars().take_while(|&c| c != ' ' && c != ',').collect();
                src = Some(first);
            }
        }
        let Some(src) = src.filter(|s| !s.is_empty()) else { continue };
        if let Some(u) = vela_engine::url::resolve(&d.url, &src) {
            let im = image::get(&u);
            d.nm(cur).img = im;
        }
    }
}

pub fn notice_unsupported(u: &str) {
    notice(&format!("Endereço não suportado: {u}"));
}
