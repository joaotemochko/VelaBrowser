//! A janela do Vela: abas, barra de endereco, entrada e o laco de trabalho.
//!
//! Cada aba guarda a sua pagina viva (DOM, JS, imagens, folhas, historico,
//! rolagem). So a aba ativa roda JS, timers e processa entregas da rede; as
//! outras ficam congeladas e continuam de onde pararam ao voltar. A politica
//! (quem fica ativa, quando descartar por memoria) e do `vela-tabs`.

use crate::core::Core;
use crate::host::{ancestor, build_submit, is_text_input, notice, notice_now, option_selected, Pend};
use crate::page::{notice_unsupported, zero_string, Tab, G, START_PAGE};
use std::rc::Rc;
use vela_engine::dom::{NodeId, NONE, N_ELEM};
use vela_engine::gfx::{rect, Fb, Rect};
use vela_engine::net::{self, Fetch, ResourceType};
use vela_engine::paint::{self, image};
use vela_engine::text::font::{self, text_center, text_draw, text_width, UiFont, FONT_SMALL, FONT_TITLE, FONT_UI};
use vela_engine::text::woff;
use vela_engine::util::{ieq, istarts, time_ms};
use vela_tabs::{Action, TabManager, TabPolicy};

pub const TABBAR: i32 = 38;
pub const TOP: i32 = TABBAR + 56;
pub const SCROLLBAR: i32 = 10;
const MAX_TABS: usize = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum K {
    Char(char),
    Enter,
    Backspace,
    Delete,
    Esc,
    Tab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PgUp,
    PgDn,
}

#[derive(Clone, Copy, Debug)]
pub struct KeyEv {
    pub k: K,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum Menu {
    Reload,
    Home,
    Back,
    FocusAddr,
}

struct Theme {
    dark: bool,
    win_bg: u32,
    text: u32,
    text2: u32,
    text3: u32,
    accent: u32,
    ctrl_border: u32,
    sep: u32,
    hover: u32,
    field_bg: u32,
}
const LIGHT: Theme = Theme {
    dark: false,
    win_bg: 0xFFFFFF,
    text: 0x1C1C1E,
    text2: 0x48484A,
    text3: 0x8E8E93,
    accent: 0x1A73E8,
    ctrl_border: 0xD1D1D6,
    sep: 0xE5E5EA,
    hover: 0xEDEDF0,
    field_bg: 0xF5F5F7,
};

/// O que o laco deve fazer depois de um passo.
pub struct Step {
    pub dirty: bool,
    /// None = esperar eventos; Some(ms) = acordar em ms
    pub wait: Option<u64>,
}

pub struct Browser {
    pub g: G,
    tabs: Vec<Tab>,
    mgr: TabManager,
    cur: u32,
    pub frame: Vec<u32>,
    bubble: String,
    bubble_r: Rect,
    loading: bool,
    th: Theme,
    user: bool,
    urgent: bool,
    dirty: bool,
    mx: i32,
    my: i32,
    tabs_tick_at: u64,
    pub private: bool,
    /// pedido de encerrar (ultima aba fechada, Ctrl+Q, Ctrl+Shift+W)
    pub quit: bool,
}

fn prev_boundary(s: &str, i: usize) -> usize {
    let mut j = i.saturating_sub(1);
    while j > 0 && !s.is_char_boundary(j) {
        j -= 1;
    }
    j
}
fn next_boundary(s: &str, i: usize) -> usize {
    let mut j = (i + 1).min(s.len());
    while j < s.len() && !s.is_char_boundary(j) {
        j += 1;
    }
    j
}

fn addr_rect(w: i32) -> Rect {
    rect(96, TABBAR + 12, w - 200, 32)
}
fn go_rect(w: i32) -> Rect {
    rect(w - 92, TABBAR + 12, 76, 32)
}
fn reload_rect() -> Rect {
    rect(54, TABBAR + 12, 32, 32)
}
fn back_rect() -> Rect {
    rect(16, TABBAR + 12, 32, 32)
}

fn ui_button(fb: &mut Fb, r: Rect, label: &str, th: &Theme, primary: bool, hover: bool) {
    let bg = if primary {
        if hover {
            0x1668D8
        } else {
            th.accent
        }
    } else if hover {
        th.hover
    } else {
        th.field_bg
    };
    fb.round_rect(r, 9, bg);
    if !primary {
        fb.round_border(r, 9, th.ctrl_border, 255);
    }
    let bold = UiFont { px: FONT_UI.px, weight: 600 };
    text_center(fb, &bold, r, label, if primary { 0xFFFFFF } else { th.text });
}

/// desenha com um recorte temporario
fn clipped(fb: &mut Fb, r: Rect, f: impl FnOnce(&mut Fb)) {
    let saved = fb.clip;
    fb.clip = saved.and(r);
    f(fb);
    fb.clip = saved;
}

impl Browser {
    pub fn new(core: Rc<Core>, w: i32, h: i32, private: bool) -> Browser {
        let mut g = G {
            core,
            w,
            h,
            editing: false,
            addr_all: false,
            hlog: Vec::new(),
            nav_counter: 0,
            page_gen_counter: 1,
            win_title: "Vela".into(),
            win_title_dirty: true,
        };
        if !private {
            g.hlog_load();
        }
        let (vw, vh) = g.view();
        vela_engine::css::set_viewport(vw, vh);
        Browser {
            g,
            tabs: Vec::new(),
            mgr: TabManager::new(TabPolicy::default()),
            cur: 0,
            frame: vec![0xFFFFFF; (w.max(1) * h.max(1)) as usize],
            bubble: String::new(),
            bubble_r: rect(0, 0, 0, 0),
            loading: false,
            th: LIGHT,
            user: false,
            urgent: false,
            dirty: true,
            mx: -1,
            my: -1,
            tabs_tick_at: 0,
            private,
            quit: false,
        }
    }

    fn ti(&self, id: u32) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }
    fn ci(&self) -> Option<usize> {
        self.ti(self.cur)
    }
    fn cur_tab(&self) -> Option<&Tab> {
        self.ci().map(|i| &self.tabs[i])
    }
    fn order(&self) -> Vec<u32> {
        self.mgr.tabs().iter().map(|t| t.id).collect()
    }
    fn shown(&self) -> String {
        self.cur_tab().map(|t| t.shown()).unwrap_or_default()
    }
    fn has_doc(&self) -> bool {
        self.cur_tab().is_some_and(|t| t.has_doc())
    }
    fn view(&self) -> (i32, i32) {
        self.g.view()
    }

    pub fn resize(&mut self, w: i32, h: i32) {
        let (w, h) = (w.max(1), h.max(1));
        if w == self.g.w && h == self.g.h {
            return;
        }
        self.g.w = w;
        self.g.h = h;
        let (vw, vh) = self.g.view();
        vela_engine::css::set_viewport(vw, vh);
        self.frame = vec![0xFFFFFF; (w * h) as usize];
        if let Some(i) = self.ci() {
            self.tabs[i].need_layout = true;
            self.tabs[i].sh.page_dirty.set(true);
        }
        self.dirty = true;
    }

    /// Navegar a aba ativa (adiado para o laco).
    pub fn navigate(&mut self, url: &str) {
        if let Some(i) = self.ci() {
            self.tabs[i].sh.navigate(Pend::get(url));
        }
    }

    fn do_pending(&mut self) {
        for _ in 0..16 {
            let Some(i) = self.ci() else { return };
            let Some(p) = self.tabs[i].sh.pend.borrow_mut().take() else { return };
            self.dirty = true;
            if p.newtab > 0 {
                self.tab_new(Some(&p.url), p.newtab == 2);
                continue;
            }
            let g = &mut self.g;
            let t = &mut self.tabs[i];
            let u = p.url.as_str();
            if u == "vela:back" {
                t.go_back(g);
            } else if istarts(u, "javascript:") {
                if let Some(js) = &t.js {
                    js.eval_url(&u[11..]);
                }
            } else if istarts(u, "http://") || istarts(u, "https://") || istarts(u, "about:") || istarts(u, "vela:") {
                t.load(g, u, &p.method, p.body, &p.ctype, true);
            } else {
                notice_unsupported(u);
            }
        }
    }

    // ============================================================= abas
    fn tab_switch(&mut self, id: u32) {
        if id == self.cur {
            return;
        }
        let Some(i) = self.ti(id) else { return };
        if let Some(c) = self.ci() {
            self.tabs[c].title_changed(&mut self.g);
        }
        self.cur = id;
        image::set_swap(self.tabs[i].images.clone());
        self.g.editing = false;
        let acts = self.mgr.activate(id, time_ms());
        let g = &mut self.g;
        let t = &mut self.tabs[i];
        t.need_layout = true;
        t.sh.page_dirty.set(true);
        if !t.lazy_url.is_empty() {
            let u = std::mem::take(&mut t.lazy_url);
            t.load(g, &u, "GET", None, "", false);
        } else if t.discarded && !t.shown().is_empty() {
            t.reload_restoring(g);
            self.mgr.restored(id);
        } else if t.has_doc() {
            t.relayout(g);
        }
        image::retry_failed(); // canceladas enquanto a aba estava atras
        t.discarded = false;
        if !g.editing {
            t.addr = t.shown();
            t.addr_cur = t.addr.len();
        }
        t.title_changed(g);
        self.dirty = true;
        self.apply_actions(acts);
    }

    /// Aba nova; `url` None = pagina inicial com a barra de endereco em foco.
    pub fn tab_new(&mut self, url: Option<&str>, background: bool) {
        if self.tabs.len() >= MAX_TABS {
            notice("Abas demais: feche alguma.");
            return;
        }
        let (id, acts) = self.mgr.open(url.unwrap_or(""), background, time_ms());
        let mut t = Tab::new(id);
        if background {
            if let Some(u) = url {
                t.lazy_url = u.to_string();
                *t.sh.shown.borrow_mut() = u.to_string();
                t.title = vela_engine::url::Url::parse(u).map(|p| p.host).unwrap_or_else(|| u.to_string());
            }
            self.tabs.push(t);
            self.apply_actions(acts);
            self.dirty = true;
            return;
        }
        self.tabs.push(t);
        self.apply_actions(acts);
        self.tab_switch(id);
        let i = self.ti(id).unwrap();
        match url {
            Some(u) => self.tabs[i].load(&mut self.g, u, "GET", None, "", false),
            None => {
                self.g.editing = true;
                self.g.addr_all = false;
                self.tabs[i].addr.clear();
                self.tabs[i].addr_cur = 0;
            }
        }
    }

    pub fn tab_close(&mut self, id: u32) {
        let Some(i) = self.ti(id) else { return };
        let acts = self.mgr.close(id, time_ms());
        let next = self.mgr.active();
        if id == self.cur {
            self.tabs[i].page_req = false;
            self.tabs[i].teardown(&mut self.g);
            self.cur = 0;
        }
        let t = self.tabs.remove(i);
        drop(t);
        self.apply_actions(acts);
        let order = self.order();
        let n = next.filter(|n| self.ti(*n).is_some()).or(order.last().copied());
        match n {
            Some(n) if self.cur == 0 || n != self.cur => self.tab_switch(n),
            Some(_) => {}
            // fechou a ultima: como Chrome/Firefox, encerra o navegador
            // (a aba em branco so mantem o estado valido ate a saida)
            None => {
                self.quit = true;
                self.tab_new(None, false)
            }
        }
        self.dirty = true;
    }

    /// acoes da politica (vela-tabs)
    fn apply_actions(&mut self, acts: Vec<Action>) {
        for a in acts {
            if let Action::Discard(id) = a {
                if id == self.cur {
                    continue;
                }
                let Some(i) = self.ti(id) else { continue };
                let t = &mut self.tabs[i];
                if !t.discarded && t.lazy_url.is_empty() {
                    t.free_page();
                    t.discarded = true;
                    println!("[vela] aba descartada (memoria/ociosa): {}", t.shown());
                }
            }
            // Freeze/Thaw: abas em segundo plano ja nao rodam nada; Restore: em tab_switch
        }
    }

    /// a cada poucos segundos: memoria da aba ativa e politica
    fn tabs_tick(&mut self) {
        let now = time_ms();
        if now < self.tabs_tick_at {
            return;
        }
        self.tabs_tick_at = now + 5000;
        if let Some(i) = self.ci() {
            let t = &self.tabs[i];
            let nodes = t.doc().map(|d| d.borrow().nnodes() as u64).unwrap_or(0);
            let mem = nodes * 600 + image::set_bytes(&t.images) as u64 + t.sh.dl.borrow().it.len() as u64 * 160;
            self.mgr.report_memory(t.id, mem);
            self.mgr.set_loading(t.id, t.busy());
        }
        let acts = self.mgr.tick(now, false);
        self.apply_actions(acts);
    }

    fn tab_at(&self, i: usize) -> Option<u32> {
        self.mgr.tabs().get(i).map(|t| t.id)
    }

    fn tab_cycle(&mut self, d: i32) {
        let n = self.tabs.len() as i32;
        if n < 2 {
            return;
        }
        let order = self.order();
        let p = order.iter().position(|&x| x == self.cur).unwrap_or(0) as i32;
        if let Some(id) = self.tab_at((((p + d) % n + n) % n) as usize) {
            self.tab_switch(id);
        }
    }

    // ---- sessao: as abas abertas voltam na proxima vez (cifrado no perfil);
    // so a ativa carrega, as outras quando forem clicadas
    pub fn session_save(&mut self) {
        if self.private {
            return;
        }
        if let Some(i) = self.ci() {
            self.tabs[i].title_changed(&mut self.g);
        }
        let mut b = String::new();
        for id in self.order() {
            let Some(i) = self.ti(id) else { continue };
            let t = &self.tabs[i];
            let u = t.shown();
            if !istarts(&u, "http://") && !istarts(&u, "https://") && !istarts(&u, "vela:") {
                continue;
            }
            b.push_str(&format!("{}\t{}\t{}\n", if id == self.cur { '*' } else { '-' }, u, t.title.replace(['\t', '\n'], " ")));
        }
        self.g.core.save("sessao", b.as_bytes());
        zero_string(b);
    }

    pub fn session_restore(&mut self) -> bool {
        let Some(d) = self.g.core.load("sessao") else { return false };
        let s = String::from_utf8_lossy(&d).into_owned();
        let mut active = None;
        let mut first = None;
        for line in s.split('\n') {
            let mut it = line.splitn(3, '\t');
            let (Some(m), Some(u)) = (it.next(), it.next()) else { continue };
            if self.tabs.len() >= MAX_TABS {
                break;
            }
            let (id, acts) = self.mgr.open(u, true, time_ms());
            let mut t = Tab::new(id);
            t.lazy_url = u.to_string();
            *t.sh.shown.borrow_mut() = u.to_string();
            if let Some(ti) = it.next().filter(|x| !x.is_empty()) {
                t.title = ti.to_string();
            }
            self.tabs.push(t);
            self.apply_actions(acts);
            first.get_or_insert(id);
            if m == "*" {
                active = Some(id);
            }
        }
        zero_string(s);
        match active.or(first) {
            Some(id) => {
                self.tab_switch(id);
                true
            }
            None => false,
        }
    }

    // ============================================================ entrada
    pub fn click(&mut self, x: i32, y: i32, ctrl: bool) {
        self.user = true;
        self.urgent = true;
        self.dirty = true;
        self.mx = x;
        self.my = y;
        if y < TABBAR {
            self.tabs_click(x, y, ctrl);
            return;
        }
        let w = self.g.w;
        if addr_rect(w).has(x, y) {
            if !self.g.editing {
                self.focus_addr();
            } else {
                self.g.addr_all = false;
            }
        } else if self.g.editing {
            self.stop_editing();
        }
        if go_rect(w).has(x, y) {
            self.go();
        } else if reload_rect().has(x, y) {
            self.menu(Menu::Reload);
        } else if back_rect().has(x, y) {
            self.navigate("vela:back");
        } else if y >= TOP && x < self.view().0 && self.has_doc() {
            let i = self.ci().unwrap();
            page_click(&mut self.tabs[i], x, y - TOP, ctrl);
        }
    }

    fn focus_addr(&mut self) {
        let s = self.shown();
        self.g.editing = true;
        self.g.addr_all = true;
        if let Some(i) = self.ci() {
            self.tabs[i].addr = s;
            self.tabs[i].addr_cur = self.tabs[i].addr.len();
        }
    }
    fn stop_editing(&mut self) {
        self.g.editing = false;
        let s = self.shown();
        if let Some(i) = self.ci() {
            self.tabs[i].addr = s;
            self.tabs[i].addr_cur = self.tabs[i].addr.len();
        }
    }

    fn go(&mut self) {
        let a = self.cur_tab().map(|t| t.addr.clone()).unwrap_or_default();
        if !a.trim().is_empty() {
            let u = vela_engine::url::from_input(a.trim());
            self.navigate(&u);
        }
        self.g.editing = false;
    }

    fn tabs_click(&mut self, x: i32, y: i32, ctrl: bool) {
        let order = self.order();
        for (i, &id) in order.iter().enumerate() {
            if !self.tab_rect(i).has(x, y) {
                continue;
            }
            if self.tab_close_rect(i).has(x, y) || ctrl {
                self.tab_close(id); // x ou botao do meio
            } else {
                self.tab_switch(id);
            }
            return;
        }
        if self.newtab_rect().has(x, y) {
            self.tab_new(None, false);
        }
    }

    pub fn menu(&mut self, m: Menu) {
        self.user = true;
        self.urgent = true;
        self.dirty = true;
        match m {
            Menu::Reload => {
                let s = self.shown();
                if !s.is_empty() {
                    self.navigate(&s);
                }
            }
            Menu::Home => self.navigate(START_PAGE),
            Menu::Back => self.navigate("vela:back"),
            Menu::FocusAddr => self.focus_addr(),
        }
    }

    pub fn wheel(&mut self, dy: i32) {
        if let Some(t) = self.cur_tab() {
            t.sh.scroll_to(t.scroll() - dy);
        }
        self.user = true;
        self.dirty = true;
    }

    pub fn mouse_move(&mut self, x: i32, y: i32) {
        if x == self.mx && y == self.my {
            return;
        }
        // so redesenha se mudar o que esta sob o mouse (botoes, balao do link)
        if y < TOP || self.my < TOP || self.bubble_text(x, y) != self.bubble {
            self.dirty = true;
        }
        self.mx = x;
        self.my = y;
    }

    pub fn paste(&mut self, s: &str) {
        for c in s.chars() {
            if c == '\n' || c == '\r' || c == '\t' {
                continue;
            }
            self.key(KeyEv { k: K::Char(c), ctrl: false, shift: false, alt: false });
        }
    }

    pub fn key(&mut self, e: KeyEv) {
        self.user = true;
        self.urgent = true;
        self.dirty = true;
        if e.ctrl {
            let used = match e.k {
                K::Char('t') => {
                    self.tab_new(None, false);
                    true
                }
                K::Char('q') => {
                    self.quit = true;
                    true
                }
                K::Char('w') if e.shift => {
                    self.quit = true;
                    true
                }
                K::Char('w') => {
                    self.tab_close(self.cur);
                    true
                }
                K::Tab => {
                    self.tab_cycle(if e.shift { -1 } else { 1 });
                    true
                }
                K::Char(c @ '1'..='8') => {
                    if let Some(id) = self.tab_at(c as usize - '1' as usize) {
                        self.tab_switch(id);
                    }
                    true
                }
                K::Char('9') => {
                    if let Some(id) = self.order().last().copied() {
                        self.tab_switch(id);
                    }
                    true
                }
                K::Char('l') => {
                    self.focus_addr();
                    true
                }
                K::Char('r') => {
                    self.menu(Menu::Reload);
                    true
                }
                _ => false,
            };
            if used {
                if let Some(i) = self.ci() {
                    self.tabs[i].sh.page_dirty.set(true);
                }
                return;
            }
        }
        if e.alt {
            match e.k {
                K::Left => return self.menu(Menu::Back),
                K::Home => return self.menu(Menu::Home),
                _ => {}
            }
        }
        let Some(i) = self.ci() else { return };
        if self.g.editing {
            let g = &mut self.g;
            let t = &mut self.tabs[i];
            let mut k = e.k;
            if g.addr_all && (matches!(k, K::Backspace | K::Delete) || matches!(k, K::Char(c) if !c.is_control())) {
                t.addr.clear();
                t.addr_cur = 0;
                if matches!(k, K::Backspace | K::Delete) {
                    g.addr_all = false;
                    return;
                }
            }
            if k != K::Enter {
                g.addr_all = false;
            }
            if e.ctrl && matches!(k, K::Char(_)) {
                k = K::Tab; // Ctrl+letra sem atalho: ignora
            }
            match k {
                K::Enter => {
                    self.go();
                }
                K::Backspace if t.addr_cur > 0 => {
                    let p = prev_boundary(&t.addr, t.addr_cur);
                    t.addr.replace_range(p..t.addr_cur, "");
                    t.addr_cur = p;
                }
                K::Delete if t.addr_cur < t.addr.len() => {
                    let n = next_boundary(&t.addr, t.addr_cur);
                    t.addr.replace_range(t.addr_cur..n, "");
                }
                K::Left if t.addr_cur > 0 => t.addr_cur = prev_boundary(&t.addr, t.addr_cur),
                K::Right if t.addr_cur < t.addr.len() => t.addr_cur = next_boundary(&t.addr, t.addr_cur),
                K::Home => t.addr_cur = 0,
                K::End => t.addr_cur = t.addr.len(),
                K::Esc => self.stop_editing(),
                K::Char(c) if !c.is_control() && t.addr.len() < 8000 => {
                    t.addr.insert(t.addr_cur, c);
                    t.addr_cur += c.len_utf8();
                }
                _ => {}
            }
            return;
        }
        let focus = self.tabs[i].doc().map(|d| d.borrow().focus).unwrap_or(NONE);
        if focus != NONE {
            field_key(&mut self.tabs[i], focus, e);
            return;
        }
        let t = &self.tabs[i];
        let mut prevented = false;
        if let (Some(js), true) = (&t.js, t.has_doc()) {
            let (name, code): (String, i32) = match e.k {
                K::Char(c) => (
                    c.to_string(),
                    if c.is_ascii_lowercase() {
                        c as i32 - 32
                    } else if (c as u32) < 128 {
                        c as i32
                    } else {
                        0
                    },
                ),
                K::Down => ("ArrowDown".into(), 40),
                K::Up => ("ArrowUp".into(), 38),
                K::Left => ("ArrowLeft".into(), 37),
                K::Right => ("ArrowRight".into(), 39),
                K::Esc => ("Escape".into(), 27),
                K::Enter => ("Enter".into(), 13),
                K::Backspace => ("Backspace".into(), 8),
                K::PgDn => ("PageDown".into(), 34),
                K::PgUp => ("PageUp".into(), 33),
                K::Home => ("Home".into(), 36),
                K::End => ("End".into(), 35),
                K::Tab => ("Tab".into(), 9),
                K::Delete => ("Delete".into(), 46),
            };
            prevented = js.key(NONE, &name, code);
        }
        if prevented {
            return;
        }
        let (_, vh) = self.view();
        let s = t.scroll();
        match e.k {
            K::Down => t.sh.scroll_to(s + 40),
            K::Up => t.sh.scroll_to(s - 40),
            K::PgDn | K::Char(' ') => t.sh.scroll_to(s + vh - 40),
            K::PgUp => t.sh.scroll_to(s - vh + 40),
            K::Home => t.sh.scroll_to(0),
            K::End => {
                let h = t.sh.dl.borrow().height;
                t.sh.scroll_to(h)
            }
            K::Backspace => self.navigate("vela:back"),
            K::Enter => {
                if !t.has_doc() {
                    self.go();
                }
            }
            K::Char(c) if !c.is_control() && !e.ctrl && c != ' ' => {
                // digitar fora de um campo comeca um endereco
                self.g.editing = true;
                let t = &mut self.tabs[i];
                t.addr = c.to_string();
                t.addr_cur = t.addr.len();
            }
            _ => {}
        }
    }

    // ========================================================= trabalho
    fn fonts(&mut self) {
        let reqs = font::take_requests();
        if reqs.is_empty() {
            return;
        }
        let top = self.shown();
        for (face, url) in reqs {
            net::fetch(
                Fetch::get(&url, if top.is_empty() { None } else { Some(&top) }, ResourceType::Font),
                false,
                None,
                |r| if r.status == 200 && r.body.len() < 16 << 20 { woff::decode(&r.body) } else { None },
                move |r| font::deliver(face, r.flatten()),
            );
        }
    }

    /// Um passo do laco: entregas da rede, um script, timers, relayout.
    pub fn step(&mut self) -> Step {
        let user = std::mem::take(&mut self.user);
        let urgent = std::mem::take(&mut self.urgent);
        self.do_pending();
        self.tabs_tick();
        if net::pump() > 0 {
            self.dirty = true;
        }
        self.fonts();
        let mut busy = false;
        let mut next = -1;
        if let Some(i) = self.ci() {
            let g = &mut self.g;
            let t = &mut self.tabs[i];
            if t.process_inbox(g) {
                self.dirty = true;
            }
            if image::pump() {
                t.need_layout = true;
            }
            t.image_events();
            if font::pump() {
                t.need_layout = true;
            }
            if t.waiting_css_expired() {
                t.first_paint(g);
                self.dirty = true;
            }
            // trabalho na thread principal: um script por volta
            if t.has_doc() && !user && !t.waiting_css && t.scripts_active() {
                busy = true;
                t.script_step(g);
            }
        }
        self.do_pending();
        if let Some(i) = self.ci() {
            let t = &mut self.tabs[i];
            if t.js.is_some() && t.has_doc() && !t.scripts_active() && !t.waiting_css {
                let now = time_ms();
                if now - t.last_tick >= 15 {
                    t.last_tick = now;
                    next = t.js.as_ref().map(|j| j.tick(now)).unwrap_or(-1);
                    t.run_queued_scripts();
                } else {
                    next = 15;
                }
            }
        }
        self.do_pending();
        if let Some(i) = self.ci() {
            let g = &mut self.g;
            let t = &mut self.tabs[i];
            if t.sh.title_dirty.take() {
                t.title_changed(g);
                self.dirty = true;
            }
            if t.sh.url_dirty.take() {
                if !g.editing {
                    t.addr = t.shown();
                    t.addr_cur = t.addr.len();
                }
                self.dirty = true;
            }
            // relayout: na hora se foi o usuario ou uma imagem; mudancas do JS
            // esperam 3x o custo do ultimo relayout (min. 300 ms)
            let ddirty = t.doc().is_some_and(|d| d.borrow().dirty);
            if t.has_doc() && !t.waiting_css && (ddirty || t.need_layout) {
                let gap = (t.layout_cost * 3).max(300);
                if urgent || t.need_layout || time_ms() - t.last_layout >= gap || (!busy && next < 0) {
                    t.relayout(g);
                    self.dirty = true;
                } else {
                    busy = true;
                }
            }
            let was = self.loading;
            self.loading = t.page_req || t.waiting_css || (t.has_doc() && (t.scripts_active() || image::pending() || t.css_pending()));
            if t.page_req || net::busy() || t.css_pending() {
                busy = true;
            }
            if self.loading != was {
                self.dirty = true;
            }
            if t.sh.page_dirty.get() {
                self.dirty = true;
            }
        }
        if self.g.win_title_dirty {
            self.dirty = true;
        }
        if notice_now().is_none() && !self.bubble.is_empty() && self.bubble_text(self.mx, self.my) != self.bubble {
            self.dirty = true;
        }
        let dirty = std::mem::take(&mut self.dirty);
        let wait = if busy {
            Some(2)
        } else if (0..250).contains(&next) {
            Some(next.min(30) as u64)
        } else if !self.bubble.is_empty() {
            Some(250) // o aviso some sozinho
        } else {
            None
        };
        Step { dirty, wait }
    }

    /// pagina carregada e parada (modo captura)
    pub fn settled(&self) -> bool {
        self.cur_tab().is_some_and(|t| t.has_doc() && !self.loading && !t.page_req && t.sh.pend.borrow().is_none())
    }
    pub fn scroll_to(&mut self, y: i32) {
        if let Some(t) = self.cur_tab() {
            t.sh.scroll_to(y);
            t.sh.page_dirty.set(true);
        }
    }
    /// diagnostico: o DOM final
    pub fn dump_html(&self) -> Option<String> {
        let d = self.cur_tab()?.doc()?;
        let d = d.borrow();
        let mut s = String::new();
        d.serialize(d.root, &mut s, true);
        Some(s)
    }
    /// diagnostico: caixas do layout
    pub fn dump_boxes(&self) -> Option<String> {
        let d = self.cur_tab()?.doc()?;
        let s = d.borrow().dump_boxes();
        Some(s)
    }
    pub fn mouse_pos(&self) -> (i32, i32) {
        (self.mx, self.my)
    }

    // ============================================================ desenho
    fn tab_w(&self) -> i32 {
        let n = self.tabs.len() as i32;
        let w = if n > 0 { (self.g.w - 56) / n } else { 240 };
        w.clamp(60, 240)
    }
    fn tab_rect(&self, i: usize) -> Rect {
        let tw = self.tab_w();
        rect(8 + i as i32 * tw, 6, tw - 4, TABBAR - 6)
    }
    fn tab_close_rect(&self, i: usize) -> Rect {
        let r = self.tab_rect(i);
        rect(r.x + r.w - 24, r.y + 6, 18, 18)
    }
    fn newtab_rect(&self) -> Rect {
        rect(8 + self.tabs.len() as i32 * self.tab_w() + 2, 9, 26, 24)
    }

    /// balao no canto inferior esquerdo: aviso ou link sob o mouse
    fn bubble_text(&self, mx: i32, my: i32) -> String {
        if let Some(n) = notice_now() {
            return n;
        }
        let Some(t) = self.cur_tab() else { return String::new() };
        if my < TOP || mx >= self.view().0 || mx < 0 {
            return String::new();
        }
        let Some(d) = t.doc() else { return String::new() };
        let n = t.sh.hit(mx, my - TOP);
        let Ok(dd) = d.try_borrow() else { return String::new() };
        let mut a = n;
        while a != NONE && dd.valid(a) {
            if dd.is(a, "a") {
                if let Some(h) = dd.attr(a, "href") {
                    return vela_engine::url::resolve(&dd.url, h).unwrap_or_default();
                }
            }
            a = dd.n(a).parent;
        }
        String::new()
    }

    fn draw_start(&self, fb: &mut Fb) {
        let th = &self.th;
        let (w, h) = (self.g.w, self.g.h);
        let top = TOP;
        let (cx, cy) = (w / 2, top + 120);
        fb.fill(rect(0, top, w, h - top), th.win_bg);
        fb.disc(cx, cy, 42, 0x1A84FF, 255);
        fb.disc(cx, cy, 36, 0xFFFFFF, 255);
        const DX: [i32; 12] = [0, 15, 26, 30, 26, 15, 0, -15, -26, -30, -26, -15];
        const DY: [i32; 12] = [-30, -26, -15, 0, 15, 26, 30, 26, 15, 0, -15, -26];
        for k in 0..12 {
            fb.line(cx + DX[k] * 9 / 10, cy + DY[k] * 9 / 10, cx + DX[k], cy + DY[k], 2, 0xA0A0A8, 255);
        }
        fb.line(cx, cy, cx + 16, cy - 16, 7, 0xFF3B30, 255);
        fb.line(cx, cy, cx - 16, cy + 16, 7, 0xC7C7CC, 255);
        fb.disc(cx, cy, 4, 0x3A3A3C, 255);
        text_center(fb, &FONT_TITLE, rect(0, top + 166, w, 30), "Vela", th.text);
        text_center(fb, &FONT_UI, rect(0, top + 202, w, 20), "Digite um endereço ou uma pesquisa e pressione Enter.", th.text2);
        text_center(fb, &FONT_SMALL, rect(0, top + 232, w, 18), "Ex.: wikipedia.org,  news.ycombinator.com,  github.com", th.text3);
        text_center(
            fb,
            &FONT_SMALL,
            rect(0, top + 252, w, 18),
            "vela:historico  -  vela:sobre  -  Ctrl+L endereço, Ctrl+T aba nova, F5 recarregar, Alt+← voltar",
            th.text3,
        );
    }

    fn draw_tabs(&self, fb: &mut Fb, mx: i32, my: i32) {
        let th = &self.th;
        let strip = if th.dark { 0x1E1F23 } else { 0xDEDEE3 };
        let active = if th.dark { 0x2A2B30 } else { 0xF2F2F6 };
        fb.fill(rect(0, 0, self.g.w, TABBAR), strip);
        let order = self.order();
        for (i, &id) in order.iter().enumerate() {
            let Some(ti) = self.ti(id) else { continue };
            let t = &self.tabs[ti];
            let r = self.tab_rect(i);
            let on = id == self.cur;
            let hov = r.has(mx, my);
            fb.round_rect(
                rect(r.x, r.y, r.w, r.h + 10),
                9,
                if on {
                    active
                } else if hov {
                    if th.dark {
                        0x26272B
                    } else {
                        0xE9E9ED
                    }
                } else {
                    strip
                },
            );
            if !on && i + 1 < order.len() && order[i + 1] != self.cur {
                fb.fill(rect(r.x + r.w + 1, r.y + 8, 1, r.h - 14), th.sep);
            }
            let title = if on {
                let dt = t.doc_title();
                if !dt.is_empty() {
                    dt
                } else if !t.shown().is_empty() {
                    t.shown()
                } else {
                    "Nova aba".into()
                }
            } else {
                t.title.clone()
            };
            let busy = if on { self.loading } else { t.page_req || !t.sh.inbox.borrow().is_empty() };
            if busy {
                fb.disc(r.x + 14, r.y + r.h / 2, 3, th.accent, 255);
            }
            let col = if t.discarded || !t.lazy_url.is_empty() { th.text3 } else { th.text };
            clipped(fb, rect(r.x + 10, r.y, r.w - 38, r.h), |fb| {
                text_draw(fb, &FONT_SMALL, r.x + if busy { 22 } else { 12 }, r.y + 8, &title, col);
            });
            let c = self.tab_close_rect(i);
            if on || hov {
                if c.has(mx, my) {
                    fb.round_rect(c, 5, if th.dark { 0x3A3B40 } else { 0xD5D5DA });
                }
                fb.line(c.x + 5, c.y + 5, c.x + 12, c.y + 12, 1, th.text2, 255);
                fb.line(c.x + 12, c.y + 5, c.x + 5, c.y + 12, 1, th.text2, 255);
            }
        }
        let nr = self.newtab_rect();
        if nr.has(mx, my) {
            fb.round_rect(nr, 6, if th.dark { 0x3A3B40 } else { 0xD0D0D6 });
        }
        fb.line(nr.x + 13, nr.y + 6, nr.x + 13, nr.y + 17, 2, th.text2, 255);
        fb.line(nr.x + 7, nr.y + 12, nr.x + 19, nr.y + 12, 2, th.text2, 255);
    }

    /// Desenha o quadro em `self.frame`.
    pub fn draw(&mut self) {
        let mut frame = std::mem::take(&mut self.frame);
        let (w, h) = (self.g.w, self.g.h);
        if frame.len() != (w * h) as usize {
            frame = vec![0xFFFFFF; (w * h) as usize];
            if let Some(t) = self.cur_tab() {
                t.sh.page_dirty.set(true);
            }
        }
        {
            let mut fb = Fb::new(&mut frame, w, h);
            self.draw_into(&mut fb);
        }
        self.frame = frame;
        self.g.win_title_dirty = false;
    }

    fn draw_into(&mut self, fb: &mut Fb) {
        let (mx, my) = (self.mx, self.my);
        let (w, h) = (self.g.w, self.g.h);
        let (vw, vh) = self.view();
        let bt = self.bubble_text(mx, my);
        let bubble_changed = bt != self.bubble;
        let page = rect(0, TOP, vw, h - TOP);
        match self.cur_tab().filter(|t| t.has_doc()) {
            None => self.draw_start(fb),
            Some(t) => {
                let dl = t.sh.dl.borrow();
                if t.sh.page_dirty.get() {
                    paint::paint(fb, &dl, page, page, t.scroll(), dl.bg);
                    t.sh.page_dirty.set(false);
                } else if bubble_changed && self.bubble_r.w > 0 {
                    // so apaga o balao antigo
                    paint::paint(fb, &dl, page, self.bubble_r, t.scroll(), dl.bg);
                }
            }
        }
        let th = &self.th;
        if let Some(t) = self.cur_tab().filter(|t| t.has_doc()) {
            // barra de rolagem
            fb.fill(rect(vw, TOP, SCROLLBAR, h - TOP), if th.dark { 0x2A2B30 } else { 0xF0F0F3 });
            let dh = t.sh.dl.borrow().height;
            if dh > vh {
                let th_h = (vh as i64 * vh as i64 / dh as i64).max(24) as i32;
                let ty = TOP + ((vh - th_h) as i64 * t.scroll() as i64 / (dh - vh) as i64) as i32;
                fb.round_rect(rect(vw + 2, ty + 2, SCROLLBAR - 4, th_h - 4), 3, if th.dark { 0x5A5B62 } else { 0xC4C4CA });
            }
        }
        // balao
        self.bubble = bt.clone();
        self.bubble_r = rect(0, 0, 0, 0);
        if !bt.is_empty() {
            let bw = (text_width(&FONT_SMALL, &bt) + 16).min(vw - 8);
            let r = rect(4, h - 26, bw, 22);
            self.bubble_r = r;
            fb.round_rect(r, 6, if th.dark { 0x2A2B30 } else { 0xF6F6F8 });
            fb.round_border(r, 6, th.ctrl_border, 255);
            clipped(fb, rect(r.x + 8, r.y, r.w - 16, r.h), |fb| text_draw(fb, &FONT_SMALL, r.x + 8, r.y + 3, &bt, th.text2));
        }
        // barra de ferramentas
        let bar = if th.dark { 0x2A2B30 } else { 0xF2F2F6 };
        fb.fill(rect(0, TABBAR, w, 55), bar);
        fb.hline(0, TABBAR + 55, w, th.sep, 255);
        let can_back = self.cur_tab().is_some_and(|t| !t.hist.is_empty());
        let br = back_rect();
        if can_back && br.has(mx, my) {
            fb.round_rect(br, 8, th.hover);
        }
        let bc = if can_back { th.text2 } else { th.text3 };
        fb.line(br.x + 19, br.y + 9, br.x + 12, br.y + 16, 2, bc, 255);
        fb.line(br.x + 12, br.y + 16, br.x + 19, br.y + 23, 2, bc, 255);
        let rr = reload_rect();
        let rh = rr.has(mx, my);
        if rh {
            fb.round_rect(rr, 8, th.hover);
        }
        fb.ring(rr.x + 16, rr.y + 16, 8, 2, th.text2, 255);
        fb.fill(rect(rr.x + 18, rr.y + 4, 7, 6), if rh { th.hover } else { bar });
        fb.line(rr.x + 20, rr.y + 6, rr.x + 24, rr.y + 9, 2, th.text2, 255);
        let ar = addr_rect(w);
        let editing = self.g.editing;
        fb.round_rect(ar, 9, th.field_bg);
        fb.round_border(ar, 9, if editing { th.accent } else { th.ctrl_border }, 255);
        let shown = self.shown();
        let (addr, cur) = self.cur_tab().map(|t| (t.addr.clone(), t.addr_cur.min(t.addr.len()))).unwrap_or_default();
        let secure = !editing && istarts(&shown, "https://");
        if secure {
            // cadeado
            let lc = 0x1E8E3E;
            fb.ring(ar.x + 16, ar.y + 13, 4, 2, lc, 255);
            fb.round_rect(rect(ar.x + 10, ar.y + 14, 12, 9), 2, lc);
        } else {
            fb.disc(ar.x + 16, ar.y + 16, 5, th.text3, 255);
        }
        let shown_txt = if secure && addr.len() >= 8 && istarts(&addr, "https://") { &addr[8..] } else { &addr[..] };
        let mut off = 0;
        if editing {
            let cx = text_width(&FONT_UI, &addr[..cur]);
            if cx > ar.w - 50 {
                off = cx - (ar.w - 50);
            }
        }
        let addr_all = self.g.addr_all;
        clipped(fb, rect(ar.x + 28, ar.y, ar.w - 36, ar.h), |fb| {
            if editing && addr_all && !addr.is_empty() {
                fb.fill_a(rect(ar.x + 29 - off, ar.y + 6, text_width(&FONT_UI, &addr) + 2, 21), th.accent, 70);
            }
            text_draw(fb, &FONT_UI, ar.x + 30 - off, ar.y + 7, shown_txt, th.text);
            if editing && !(addr_all && !addr.is_empty()) {
                let cx = ar.x + 30 - off + text_width(&FONT_UI, &addr[..cur]);
                fb.fill(rect(cx, ar.y + 8, 2, 17), th.accent);
            }
        });
        let gr = go_rect(w);
        ui_button(fb, gr, "Ir", th, true, gr.has(mx, my));
        // carregando: linha fina de destaque sob a barra
        if self.loading {
            fb.fill(rect(0, TABBAR + 55, w, 2), th.accent);
        }
        self.draw_tabs(fb, mx, my);
    }
}

/// Clique na pagina: eventos do JS e depois a acao padrao.
fn page_click(t: &mut Tab, x: i32, y: i32, ctrl: bool) {
    let n = t.sh.hit(x, y);
    let Some(d) = t.doc() else { return };
    if n == NONE {
        let mut dd = d.borrow_mut();
        if dd.focus != NONE {
            dd.focus = NONE;
            dd.dirty = true;
        }
        return;
    }
    let mut prevented = false;
    if let Some(js) = &t.js {
        js.dispatch(n, "mousedown", x, y);
        js.dispatch(n, "mouseup", x, y);
        prevented = js.dispatch(n, "click", x, y);
        if t.sh.pend.borrow().is_some() {
            return;
        }
    }
    {
        let mut dd = d.borrow_mut();
        if !dd.valid(n) {
            return;
        }
        let old = dd.focus;
        dd.focus = if is_text_input(&dd, n) { n } else { NONE };
        if old != dd.focus {
            dd.dirty = true;
        }
    }
    if prevented {
        return;
    }
    let page_url = t.sh.url();
    let mut a = n;
    while a != NONE {
        let (is_elem, tag, parent) = {
            let dd = d.borrow();
            if !dd.valid(a) {
                return;
            }
            let nn = dd.n(a);
            (nn.typ == N_ELEM, nn.tag, nn.parent)
        };
        if !is_elem {
            a = parent;
            continue;
        }
        match tag {
            "a" => {
                let (href, target, base) = {
                    let dd = d.borrow();
                    (dd.attr(a, "href").map(str::to_string), dd.attr(a, "target").map(str::to_string), dd.url.clone())
                };
                if let Some(h) = href {
                    if istarts(&h, "javascript:") {
                        if let Some(js) = &t.js {
                            js.eval_url(&h[11..]);
                        }
                        return;
                    }
                    let Some(u) = vela_engine::url::resolve(&base, &h) else { return };
                    let newtab = if ctrl {
                        2
                    } else if target.is_some_and(|tg| ieq(&tg, "_blank")) {
                        1
                    } else {
                        0
                    };
                    t.sh.navigate(Pend { newtab, ..Pend::get(&u) });
                    return;
                }
            }
            "input" => {
                let ty = d.borrow().attr(a, "type").unwrap_or("text").to_ascii_lowercase();
                match ty.as_str() {
                    "submit" | "image" => {
                        let f = ancestor(&d.borrow(), a, "form");
                        if f != NONE {
                            user_submit(t, f, a, &page_url);
                        }
                    }
                    "checkbox" => {
                        {
                            let mut dd = d.borrow_mut();
                            let on = dd.n(a).is_checked();
                            let nm = dd.nm(a);
                            nm.checked = !on;
                            nm.touched = true;
                            dd.dirty = true;
                        }
                        if let Some(js) = &t.js {
                            js.dispatch(a, "change", 0, 0);
                        }
                    }
                    "radio" => {
                        {
                            let mut dd = d.borrow_mut();
                            let name = dd.attr(a, "name").map(str::to_string);
                            let mut scope = ancestor(&dd, a, "form");
                            if scope == NONE {
                                scope = dd.root;
                            }
                            if let Some(nm) = name {
                                let mut r = scope;
                                while r != NONE {
                                    if r != a && dd.is(r, "input") && dd.attr(r, "name") == Some(nm.as_str()) {
                                        let x = dd.nm(r);
                                        x.checked = false;
                                        x.touched = true;
                                    }
                                    r = dd.next_in_tree(r, scope);
                                }
                            }
                            let x = dd.nm(a);
                            x.checked = true;
                            x.touched = true;
                            dd.dirty = true;
                        }
                        if let Some(js) = &t.js {
                            js.dispatch(a, "change", 0, 0);
                        }
                    }
                    _ => {}
                }
                return;
            }
            "button" => {
                let (submit, f) = {
                    let dd = d.borrow();
                    (dd.attr(a, "type").is_none_or(|ty| ieq(ty, "submit")), ancestor(&dd, a, "form"))
                };
                if submit && f != NONE {
                    user_submit(t, f, a, &page_url);
                }
                return;
            }
            "select" => {
                // sem menu suspenso: cada clique passa para a proxima opcao
                let changed = {
                    let mut dd = d.borrow_mut();
                    let mut opts: Vec<NodeId> = Vec::new();
                    let mut o = dd.n(a).first;
                    while o != NONE && opts.len() < 256 {
                        if dd.is(o, "option") {
                            opts.push(o);
                        }
                        o = dd.next_in_tree(o, a);
                    }
                    let cur = opts.iter().rposition(|&o| option_selected(&dd, o)).unwrap_or(0);
                    if !opts.is_empty() {
                        for &o in &opts {
                            let x = dd.nm(o);
                            x.checked = false;
                            x.touched = true;
                            dd.del_attr(o, "selected");
                        }
                        let nx = opts[(cur + 1) % opts.len()];
                        let x = dd.nm(nx);
                        x.checked = true;
                        dd.set_attr(nx, "selected", "");
                        dd.dirty = true;
                    }
                    !opts.is_empty()
                };
                if changed {
                    if let Some(js) = &t.js {
                        js.dispatch(a, "change", 0, 0);
                    }
                }
                return;
            }
            "label" => {
                let mut dd = d.borrow_mut();
                if let Some(f) = dd.attr(a, "for").map(str::to_string) {
                    let c = dd.by_id(dd.root, &f);
                    if is_text_input(&dd, c) {
                        dd.focus = c;
                        dd.dirty = true;
                    }
                }
                return;
            }
            "summary" => {
                let mut dd = d.borrow_mut();
                if parent != NONE && dd.is(parent, "details") {
                    if dd.attr(parent, "open").is_some() {
                        dd.del_attr(parent, "open");
                    } else {
                        dd.set_attr(parent, "open", "");
                    }
                    dd.dirty = true;
                    return;
                }
            }
            _ => {}
        }
        a = parent;
    }
}

fn user_submit(t: &mut Tab, form: NodeId, submitter: NodeId, page_url: &str) {
    if let Some(js) = &t.js {
        if js.dispatch(form, "submit", 0, 0) {
            return;
        }
    }
    let Some(d) = t.doc() else { return };
    let p = build_submit(&d.borrow(), page_url, form, submitter);
    if let Some(p) = p {
        t.sh.navigate(p);
    }
}

/// Teclado num campo de texto da pagina.
fn field_key(t: &mut Tab, f: NodeId, e: KeyEv) {
    let Some(d) = t.doc() else { return };
    let mut s = {
        let dd = d.borrow();
        if !dd.valid(f) {
            return;
        }
        match &dd.n(f).value {
            Some(v) => v.clone(),
            None if dd.is(f, "textarea") => dd.text_of(f),
            None => dd.attr(f, "value").unwrap_or("").to_string(),
        }
    };
    if let Some(js) = &t.js {
        let (kn, code): (String, i32) = match e.k {
            K::Char(c) => (
                c.to_string(),
                if c.is_ascii_lowercase() {
                    c as i32 - 32
                } else if (c as u32) < 128 {
                    c as i32
                } else {
                    0
                },
            ),
            K::Enter => ("Enter".into(), 13),
            K::Backspace => ("Backspace".into(), 8),
            K::Esc => ("Escape".into(), 27),
            K::Tab => ("Tab".into(), 9),
            _ => ("Unidentified".into(), 0),
        };
        if js.key(f, &kn, code) || t.sh.pend.borrow().is_some() {
            return;
        }
        if d.borrow().focus == NONE {
            return;
        }
    }
    let is_ta = d.borrow().is(f, "textarea");
    let mut changed = false;
    match e.k {
        K::Backspace => {
            if s.pop().is_some() {
                changed = true;
            }
        }
        K::Enter => {
            if is_ta {
                s.push('\n');
                changed = true;
            } else {
                let form = ancestor(&d.borrow(), f, "form");
                if form != NONE {
                    d.borrow_mut().nm(f).value = Some(s);
                    let url = t.sh.url();
                    user_submit(t, form, NONE, &url);
                    return;
                }
            }
        }
        K::Esc => {
            let mut dd = d.borrow_mut();
            dd.focus = NONE;
            dd.dirty = true;
        }
        K::Char(c) if !c.is_control() && !e.ctrl && s.len() < 2000 => {
            s.push(c);
            changed = true;
        }
        _ => {}
    }
    if changed {
        {
            let mut dd = d.borrow_mut();
            dd.nm(f).value = Some(s);
            dd.dirty = true;
        }
        if let Some(js) = &t.js {
            js.dispatch(f, "input", 0, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vela_engine::util::base64_encode;

    fn browser() -> Browser {
        // perfil efemero: chave so em memoria (nunca toca no TPM)
        let core = Rc::new(Core::init(None).expect("nucleo"));
        net::set_client(core.client.clone());
        Browser::new(core, 1000, 700, true)
    }
    fn settle(b: &mut Browser) {
        let t0 = time_ms();
        while time_ms() - t0 < 10000 {
            let s = b.step();
            if b.settled() && s.wait.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        b.draw();
    }
    fn data(html: &str) -> String {
        format!("data:text/html;base64,{}", base64_encode(html.as_bytes()))
    }
    /// centro do elemento `id` na janela
    fn at(b: &Browser, id: &str) -> (i32, i32) {
        let t = b.cur_tab().unwrap();
        let d = t.doc().unwrap();
        let d = d.borrow();
        let n = d.by_id(d.root, id);
        assert_ne!(n, NONE, "sem #{id}");
        let nd = d.n(n);
        (nd.bx + nd.bw / 2, nd.by + nd.bh / 2 - t.scroll() + TOP)
    }
    fn pend(b: &Browser) -> Option<Pend> {
        b.cur_tab().unwrap().sh.pend.borrow_mut().take()
    }
    fn typ(b: &mut Browser, s: &str) {
        for c in s.chars() {
            b.key(KeyEv { k: K::Char(c), ctrl: false, shift: false, alt: false });
        }
    }
    fn key(b: &mut Browser, k: K, ctrl: bool) {
        b.key(KeyEv { k, ctrl, shift: false, alt: false });
    }

    #[test]
    fn link_form_tabs_address() {
        let mut b = browser();
        let page = "<!doctype html><html><head><title>Teste</title></head><body style='margin:0'>\
            <p><a id=l href='https://exemplo.invalid/x'>um link</a></p>\
            <form action='https://exemplo.invalid/busca'><input id=q name=q style='width:200px'>\
            <input type=checkbox name=c id=c><input type=submit id=s value=Ir></form>\
            <details id=d><summary id=su>mais</summary>oculto</details></body></html>";
        b.tab_new(Some(&data(page)), false);
        settle(&mut b);
        assert_eq!(b.g.win_title, "Teste - Vela");
        assert_eq!(b.cur_tab().unwrap().title, "Teste");

        // clique no link: navegacao adiada para o laco
        let (x, y) = at(&b, "l");
        b.click(x, y, false);
        assert_eq!(pend(&b).map(|p| p.url).as_deref(), Some("https://exemplo.invalid/x"));
        // Ctrl+clique: aba em segundo plano
        b.click(x, y, true);
        assert_eq!(pend(&b).map(|p| p.newtab), Some(2));

        // campo de texto, checkbox e Enter enviam o formulario
        let (x, y) = at(&b, "q");
        b.click(x, y, false);
        typ(&mut b, "vela rust");
        key(&mut b, K::Backspace, false);
        let (cx, cy) = at(&b, "c");
        b.click(cx, cy, false);
        b.click(x, y, false);
        key(&mut b, K::Enter, false);
        let p = pend(&b).expect("envio");
        assert!(p.url.starts_with("https://exemplo.invalid/busca?q=vela"), "{}", p.url);
        assert!(p.url.contains("rus&c=on"), "{}", p.url);

        // <summary> abre o <details>
        settle(&mut b);
        let (x, y) = at(&b, "su");
        b.click(x, y, false);
        {
            let d = b.cur_tab().unwrap().doc().unwrap();
            let d = d.borrow();
            assert!(d.attr(d.by_id(d.root, "d"), "open").is_some());
        }

        // abas: Ctrl+T abre com a barra em foco, Ctrl+W fecha
        key(&mut b, K::Char('t'), true);
        assert_eq!(b.tabs.len(), 2);
        assert!(b.g.editing);
        typ(&mut b, "vela:sobre");
        key(&mut b, K::Enter, false);
        settle(&mut b);
        assert_eq!(b.cur_tab().unwrap().title, "Sobre o Vela");
        key(&mut b, K::Char('1'), true);
        assert_eq!(b.cur_tab().unwrap().title, "Teste");
        key(&mut b, K::Char('2'), true);
        key(&mut b, K::Char('w'), true);
        assert_eq!(b.tabs.len(), 1);
        assert_eq!(b.cur_tab().unwrap().title, "Teste");

        // barra de endereco: Ctrl+L seleciona tudo; digitar substitui
        key(&mut b, K::Char('l'), true);
        typ(&mut b, "vela:historico");
        key(&mut b, K::Left, false);
        key(&mut b, K::Delete, false);
        typ(&mut b, "o");
        key(&mut b, K::Enter, false);
        settle(&mut b);
        assert_eq!(b.cur_tab().unwrap().title, "Histórico");
        assert_eq!(b.cur_tab().unwrap().hist.len(), 1);
        // voltar
        key(&mut b, K::Left, false);
        b.menu(Menu::Back);
        settle(&mut b);
        assert_eq!(b.cur_tab().unwrap().title, "Teste");

        // encerramento como Chrome/Firefox: Ctrl+Q, ou fechar a ultima aba
        assert!(!b.quit);
        key(&mut b, K::Char('q'), true);
        assert!(b.quit);
        b.quit = false;
        assert_eq!(b.tabs.len(), 1);
        key(&mut b, K::Char('w'), true);
        assert!(b.quit);
    }

    #[test]
    fn submit_builds_get_and_post() {
        let d = vela_engine::dom::parse_html(
            "<form id=f method=post action='/enviar'><input name=a value='1 2'><textarea name=t>oi</textarea>\
             <select name=s><option>x<option selected value=y>Y</select><input type=radio name=r value=1>\
             <input type=radio name=r value=2 checked></form>",
            "https://site.test/p?q=1",
        );
        let f = d.by_id(d.root, "f");
        let p = build_submit(&d, "https://site.test/p", f, NONE).unwrap();
        assert_eq!(p.method, "POST");
        assert_eq!(p.url, "https://site.test/enviar");
        assert_eq!(String::from_utf8(p.body.unwrap()).unwrap(), "a=1+2&t=oi&s=y&r=2");
    }
}
