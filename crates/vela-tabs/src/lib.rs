//! Abas otimizadas do Vela.
//!
//! O gerenciador decide **o que cada aba pode gastar**; o motor obedece as
//! [`Action`]s que ele devolve. Ciclo de vida:
//!
//! ```text
//!   Active ──(troca de aba)──> Background ──(ociosa 5 min)──> Frozen
//!     ^                          │   timers a 1/s              │ sem timers, sem rede,
//!     │                          │   sem layout/pintura        │ sem JS
//!     │                          └──────(memoria acabando ou ociosa 30 min)──> Discarded
//!     └────────────(usuario volta: Thaw ou Restore a partir do Snapshot)───────────┘
//! ```
//!
//! * So a aba ativa faz layout e pintura.
//! * Abas em segundo plano tem timers limitados a 1 por segundo (como o
//!   Chrome) e as congeladas nao rodam nada.
//! * Com a memoria acima do orcamento, descarta primeiro a aba usada ha mais
//!   tempo, nunca a fixada, a que toca audio ou a que tem formulario sendo
//!   preenchido.
//! * Sessao restaurada: todas as abas voltam descartadas (so URL e titulo) e
//!   carregam quando o usuario clica (restauracao preguicosa).
#![no_std]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;

pub type TabId = u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabState {
    /// Em primeiro plano: tudo liberado.
    Active,
    /// Viva em segundo plano: timers limitados, sem layout/pintura.
    Background,
    /// Viva, mas parada: sem timers, sem JS, sem rede.
    Frozen,
    /// Sem DOM nem JS na memoria; volta pelo [`Snapshot`].
    Discarded,
}

/// O minimo para recriar uma aba descartada.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub url: String,
    pub title: String,
    pub scroll_y: i32,
    /// Historico de voltar (mais antigo primeiro).
    pub back: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Tab {
    pub id: TabId,
    pub state: TabState,
    pub snapshot: Snapshot,
    pub pinned: bool,
    pub audible: bool,
    /// Formulario com texto digitado e nao enviado: descartar perderia dados.
    pub form_dirty: bool,
    pub loading: bool,
    /// Memoria estimada pelo motor (DOM + JS + imagens), em bytes.
    pub mem_bytes: u64,
    pub last_active_ms: u64,
    pub opener: Option<TabId>,
}

impl Tab {
    fn discardable(&self) -> bool {
        self.state != TabState::Active && self.state != TabState::Discarded && !self.pinned && !self.audible && !self.form_dirty
    }
}

#[derive(Debug, Clone)]
pub struct TabPolicy {
    pub freeze_after_ms: u64,
    pub discard_after_ms: u64,
    /// Orcamento total das abas vivas (0 = sem limite).
    pub memory_budget: u64,
    /// Intervalo minimo de timers em segundo plano.
    pub background_timer_ms: u64,
    /// Maximo de abas vivas ao mesmo tempo (0 = sem limite).
    pub max_live: usize,
}

impl Default for TabPolicy {
    fn default() -> Self {
        Self {
            freeze_after_ms: 5 * 60_000,
            discard_after_ms: 30 * 60_000,
            memory_budget: 1536 * 1024 * 1024,
            background_timer_ms: 1000,
            max_live: 0,
        }
    }
}

/// Ordem para o motor executar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Parar timers, JS e rede da aba (manter o DOM).
    Freeze(TabId),
    /// Voltar a rodar uma aba congelada.
    Thaw(TabId),
    /// Liberar DOM, JS e imagens; o [`Snapshot`] ja esta guardado.
    Discard(TabId),
    /// Recarregar a aba a partir do snapshot.
    Restore(TabId),
}

/// Quanto a aba pode rodar timers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimerBudget {
    Unlimited,
    /// No minimo este intervalo entre disparos.
    Throttled(u64),
    Paused,
}

pub struct TabManager {
    tabs: Vec<Tab>,
    active: Option<TabId>,
    next_id: TabId,
    policy: TabPolicy,
}

impl TabManager {
    pub fn new(policy: TabPolicy) -> Self {
        Self { tabs: Vec::new(), active: None, next_id: 1, policy }
    }

    pub fn policy(&self) -> &TabPolicy {
        &self.policy
    }
    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }
    pub fn active(&self) -> Option<TabId> {
        self.active
    }
    pub fn get(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }
    fn get_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }
    fn index(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    /// Abre uma aba ao lado da atual. Em segundo plano (clique do meio) ela
    /// carrega, mas nao pinta ate ser ativada.
    pub fn open(&mut self, url: &str, background: bool, now: u64) -> (TabId, Vec<Action>) {
        let id = self.next_id;
        self.next_id += 1;
        let opener = self.active;
        let tab = Tab {
            id,
            state: TabState::Background,
            snapshot: Snapshot { url: String::from(url), ..Default::default() },
            pinned: false,
            audible: false,
            form_dirty: false,
            loading: true,
            mem_bytes: 0,
            last_active_ms: now,
            opener,
        };
        // logo depois da aba atual (e das outras que ela ja abriu)
        let pos = match opener.and_then(|o| self.index(o)) {
            Some(i) => {
                let mut p = i + 1;
                while p < self.tabs.len() && self.tabs[p].opener == opener {
                    p += 1;
                }
                p
            }
            None => self.tabs.len(),
        };
        self.tabs.insert(pos, tab);
        let mut acts = if background { Vec::new() } else { self.activate(id, now) };
        acts.extend(self.enforce_live_limit());
        (id, acts)
    }

    /// Recria uma sessao: todas descartadas, so a escolhida e restaurada.
    pub fn restore_session(&mut self, snaps: Vec<Snapshot>, active_index: usize, now: u64) -> Vec<Action> {
        let mut ids = Vec::new();
        for s in snaps {
            let id = self.next_id;
            self.next_id += 1;
            self.tabs.push(Tab {
                id,
                state: TabState::Discarded,
                snapshot: s,
                pinned: false,
                audible: false,
                form_dirty: false,
                loading: false,
                mem_bytes: 0,
                last_active_ms: now,
                opener: None,
            });
            ids.push(id);
        }
        match ids.get(active_index).or(ids.first()) {
            Some(&id) => self.activate(id, now),
            None => Vec::new(),
        }
    }

    /// Traz uma aba para frente.
    pub fn activate(&mut self, id: TabId, now: u64) -> Vec<Action> {
        let mut acts = Vec::new();
        if self.index(id).is_none() || self.active == Some(id) {
            return acts;
        }
        if let Some(prev) = self.active.and_then(|p| self.get_mut(p)) {
            prev.state = TabState::Background;
            prev.last_active_ms = now;
        }
        let t = self.get_mut(id).expect("existe");
        match t.state {
            TabState::Discarded => acts.push(Action::Restore(id)),
            TabState::Frozen => acts.push(Action::Thaw(id)),
            _ => {}
        }
        t.state = TabState::Active;
        t.last_active_ms = now;
        self.active = Some(id);
        acts.extend(self.enforce_live_limit());
        acts
    }

    /// Fecha uma aba; devolve as acoes (ativar a proxima, se era a atual).
    /// Proxima: quem abriu esta aba, se ainda existir; senao a da direita;
    /// senao a da esquerda.
    pub fn close(&mut self, id: TabId, now: u64) -> Vec<Action> {
        let Some(i) = self.index(id) else { return Vec::new() };
        let closed = self.tabs.remove(i);
        for t in &mut self.tabs {
            if t.opener == Some(id) {
                t.opener = closed.opener;
            }
        }
        if self.active != Some(id) {
            return Vec::new();
        }
        self.active = None;
        let next = closed
            .opener
            .filter(|o| self.index(*o).is_some())
            .or_else(|| self.tabs.get(i).map(|t| t.id))
            .or_else(|| i.checked_sub(1).and_then(|j| self.tabs.get(j)).map(|t| t.id));
        match next {
            Some(n) => self.activate(n, now),
            None => Vec::new(),
        }
    }

    pub fn move_tab(&mut self, id: TabId, to: usize) {
        if let Some(i) = self.index(id) {
            let t = self.tabs.remove(i);
            let to = to.min(self.tabs.len());
            self.tabs.insert(to, t);
        }
    }

    // ------------------------------------------------------- avisos do motor
    pub fn set_pinned(&mut self, id: TabId, v: bool) {
        if let Some(t) = self.get_mut(id) {
            t.pinned = v;
        }
    }
    pub fn set_audible(&mut self, id: TabId, v: bool) {
        if let Some(t) = self.get_mut(id) {
            t.audible = v;
        }
    }
    pub fn set_form_dirty(&mut self, id: TabId, v: bool) {
        if let Some(t) = self.get_mut(id) {
            t.form_dirty = v;
        }
    }
    pub fn set_loading(&mut self, id: TabId, v: bool) {
        if let Some(t) = self.get_mut(id) {
            t.loading = v;
        }
    }
    pub fn report_memory(&mut self, id: TabId, bytes: u64) {
        if let Some(t) = self.get_mut(id) {
            t.mem_bytes = bytes;
        }
    }
    /// Navegacao/rolagem: mantem o snapshot em dia para um descarte futuro.
    pub fn update_snapshot(&mut self, id: TabId, s: Snapshot) {
        if let Some(t) = self.get_mut(id) {
            t.snapshot = s;
        }
    }

    /// Restauracao concluida: a aba volta a ter DOM.
    pub fn restored(&mut self, id: TabId) {
        let is_active = self.active == Some(id);
        if let Some(t) = self.get_mut(id) {
            if t.state == TabState::Discarded {
                t.state = if is_active { TabState::Active } else { TabState::Background };
            }
        }
    }

    pub fn live_memory(&self) -> u64 {
        self.tabs.iter().filter(|t| t.state != TabState::Discarded).map(|t| t.mem_bytes).sum()
    }

    /// Timers permitidos para a aba.
    pub fn timer_budget(&self, id: TabId) -> TimerBudget {
        match self.get(id).map(|t| (t.state, t.audible)) {
            Some((TabState::Active, _)) => TimerBudget::Unlimited,
            // audio em segundo plano precisa de timers precisos
            Some((TabState::Background, true)) => TimerBudget::Unlimited,
            Some((TabState::Background, false)) => TimerBudget::Throttled(self.policy.background_timer_ms),
            _ => TimerBudget::Paused,
        }
    }

    /// So a aba ativa faz layout e pintura.
    pub fn should_render(&self, id: TabId) -> bool {
        self.active == Some(id)
    }

    /// Chamado periodicamente (ex.: a cada 10 s) e quando o SO avisa de
    /// pouca memoria (`memory_pressure`).
    pub fn tick(&mut self, now: u64, memory_pressure: bool) -> Vec<Action> {
        let mut acts = Vec::new();
        let (freeze_after, discard_after) = (self.policy.freeze_after_ms, self.policy.discard_after_ms);
        for t in &mut self.tabs {
            let idle = now.saturating_sub(t.last_active_ms);
            match t.state {
                TabState::Background if idle >= freeze_after && !t.audible && !t.loading => {
                    t.state = TabState::Frozen;
                    acts.push(Action::Freeze(t.id));
                }
                _ => {}
            }
            if idle >= discard_after && t.discardable() {
                t.state = TabState::Discarded;
                t.mem_bytes = 0;
                acts.push(Action::Discard(t.id));
            }
        }
        let budget = self.policy.memory_budget;
        while (memory_pressure || (budget > 0 && self.live_memory() > budget)) && self.discard_lru(&mut acts) {
            if memory_pressure && self.live_memory() <= budget / 2 {
                break;
            }
        }
        acts.extend(self.enforce_live_limit());
        acts
    }

    fn discard_lru(&mut self, acts: &mut Vec<Action>) -> bool {
        let victim = self.tabs.iter_mut().filter(|t| t.discardable()).min_by_key(|t| (t.last_active_ms, u64::MAX - t.mem_bytes));
        match victim {
            Some(t) => {
                t.state = TabState::Discarded;
                t.mem_bytes = 0;
                acts.push(Action::Discard(t.id));
                true
            }
            None => false,
        }
    }

    fn enforce_live_limit(&mut self) -> Vec<Action> {
        let mut acts = Vec::new();
        let max = self.policy.max_live;
        if max == 0 {
            return acts;
        }
        while self.tabs.iter().filter(|t| t.state != TabState::Discarded).count() > max && self.discard_lru(&mut acts) {}
        acts
    }
}

#[cfg(test)]
mod tests;
