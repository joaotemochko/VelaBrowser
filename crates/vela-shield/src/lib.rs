//! Vela Shield: bloqueia rastreadores antes de qualquer byte sair do
//! navegador e limpa parametros de rastreamento das URLs.
//!
//! * Le listas no formato do EasyList/EasyPrivacy/uBlock Origin (regras de
//!   rede: `||host^`, `|`, `*`, `^`, `@@` excecoes, `$third-party`, tipos,
//!   `domain=`, `important`) e arquivos hosts (`0.0.0.0 host`).
//! * Regras cosmeticas (`##`) e expressoes regulares ainda sao ignoradas
//!   (contadas em [`ListStats`]); opcoes desconhecidas descartam a regra
//!   inteira, para nunca bloquear mais do que a lista pretendia.
//! * Indice: regras `||host^` puras ficam numa tabela por host (consulta =
//!   um acesso por sufixo do host); as outras sao indexadas pelo token mais
//!   raro que obrigatoriamente aparece na URL. Um pedido testa poucas regras
//!   mesmo com listas de dezenas de milhares de linhas.
#![no_std]

extern crate alloc;

mod clean;
mod filter;

use alloc::string::String;
use alloc::vec::Vec;
use filter::{parse_line, Line, Rule};
use hashbrown::HashMap;

pub use clean::clean_url;

/// Lista embutida (rastreadores e anuncios conhecidos).
pub const BUILTIN_LIST: &str = include_str!("../lists/vela-trackers.txt");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ResourceType {
    Other = 0,
    Document = 1,
    Subdocument = 2,
    Stylesheet = 3,
    Script = 4,
    Image = 5,
    Font = 6,
    Media = 7,
    Xhr = 8,
    WebSocket = 9,
    Ping = 10,
}

impl ResourceType {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Document,
            2 => Self::Subdocument,
            3 => Self::Stylesheet,
            4 => Self::Script,
            5 => Self::Image,
            6 => Self::Font,
            7 => Self::Media,
            8 => Self::Xhr,
            9 => Self::WebSocket,
            10 => Self::Ping,
            _ => Self::Other,
        }
    }
    pub(crate) fn bit(self) -> u16 {
        1 << (self as u8)
    }
}

/// Um pedido a avaliar.
#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    /// URL completa do recurso.
    pub url: &'a str,
    /// Host do recurso (minusculo).
    pub host: &'a str,
    /// Host do documento de topo da aba.
    pub top_host: &'a str,
    pub rtype: ResourceType,
}

impl Request<'_> {
    pub fn third_party(&self) -> bool {
        !vela_url::same_site(self.host, self.top_host)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow,
    /// Bloqueado; o texto e a regra que casou (para o painel do Shield).
    Block(String),
    /// Uma regra bloquearia, mas uma excecao `@@` liberou.
    Excepted(String),
}

impl Decision {
    pub fn blocked(&self) -> bool {
        matches!(self, Decision::Block(_))
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ListStats {
    pub network: usize,
    pub exceptions: usize,
    pub cosmetic_skipped: usize,
    pub unsupported_skipped: usize,
}

#[derive(Default)]
struct Index {
    /// `||host^` sem mais nada: host -> regras
    hosts: HashMap<String, Vec<u32>>,
    /// token obrigatorio -> regras
    tokens: HashMap<u64, Vec<u32>>,
    /// sem token util (testadas sempre)
    generic: Vec<u32>,
}

impl Index {
    fn add(&mut self, id: u32, r: &Rule) {
        if let Some(h) = r.pure_host() {
            self.hosts.entry(String::from(h)).or_default().push(id);
        } else if let Some(t) = r.best_token(&self.tokens) {
            self.tokens.entry(t).or_default().push(id);
        } else {
            self.generic.push(id);
        }
    }

    fn candidates(&self, req: &Request<'_>, url_lc: &str, out: &mut Vec<u32>) {
        out.clear();
        let mut h = req.host;
        loop {
            if let Some(v) = self.hosts.get(h) {
                out.extend_from_slice(v);
            }
            match h.find('.') {
                Some(i) => h = &h[i + 1..],
                None => break,
            }
        }
        for tok in filter::url_tokens(url_lc) {
            if let Some(v) = self.tokens.get(&tok) {
                out.extend_from_slice(v);
            }
        }
        out.extend_from_slice(&self.generic);
    }
}

#[derive(Default)]
pub struct Engine {
    rules: Vec<Rule>,
    block: Index,
    allow: Index,
    /// `@@...$document`: liberam a pagina inteira
    page_allow: Vec<u32>,
    enabled: bool,
    /// Sites em que o usuario desligou o Shield.
    paused_sites: Vec<String>,
}

impl Engine {
    /// Motor vazio (ligado).
    pub fn new() -> Self {
        Self { enabled: true, ..Default::default() }
    }

    /// Motor com a lista embutida.
    pub fn with_builtin() -> Self {
        let mut e = Self::new();
        e.add_list(BUILTIN_LIST);
        e
    }

    /// Acrescenta uma lista (EasyList, EasyPrivacy, hosts...).
    pub fn add_list(&mut self, text: &str) -> ListStats {
        let mut st = ListStats::default();
        for line in text.lines() {
            match parse_line(line) {
                Line::Rule(r) => {
                    let id = self.rules.len() as u32;
                    if r.whitelists_page() {
                        self.page_allow.push(id);
                    }
                    if r.exception {
                        st.exceptions += 1;
                        self.allow.add(id, &r);
                    } else {
                        st.network += 1;
                        self.block.add(id, &r);
                    }
                    self.rules.push(r);
                }
                Line::Cosmetic => st.cosmetic_skipped += 1,
                Line::Unsupported => st.unsupported_skipped += 1,
                Line::Skip => {}
            }
        }
        st
    }

    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }

    pub fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
    }

    /// Liga/desliga o Shield para um site (botao "este site funciona mal").
    pub fn set_paused(&mut self, site: &str, paused: bool) {
        self.paused_sites.retain(|s| s != site);
        if paused {
            self.paused_sites.push(String::from(site));
        }
    }

    pub fn check(&self, req: &Request<'_>) -> Decision {
        if !self.enabled {
            return Decision::Allow;
        }
        let top_site = vela_url::site_of(req.top_host);
        if self.paused_sites.iter().any(|s| s == top_site) {
            return Decision::Allow;
        }
        let url_lc = req.url.to_ascii_lowercase();
        let ctx = filter::Ctx { url: req.url, url_lc: &url_lc, req };
        let mut cand = Vec::new();

        self.block.candidates(req, &url_lc, &mut cand);
        let mut hit: Option<&Rule> = None;
        for &id in &cand {
            let r = &self.rules[id as usize];
            if r.matches(&ctx) {
                if r.important {
                    return Decision::Block(r.text.clone());
                }
                hit.get_or_insert(r);
            }
        }
        let Some(hit) = hit else { return Decision::Allow };

        for &id in &self.page_allow {
            let r = &self.rules[id as usize];
            if r.matches_page(req.top_host) {
                return Decision::Excepted(r.text.clone());
            }
        }

        self.allow.candidates(req, &url_lc, &mut cand);
        for &id in &cand {
            let r = &self.rules[id as usize];
            if r.matches(&ctx) {
                return Decision::Excepted(r.text.clone());
            }
        }
        Decision::Block(hit.text.clone())
    }
}

#[cfg(test)]
mod tests;
