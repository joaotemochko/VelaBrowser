//! API C das abas (`vela-tabs`): o motor pergunta quem fica ativo e
//! obedece as acoes (congelar, descongelar, descartar, restaurar).
//!
//! Toda chamada que muda o estado enfileira acoes; o motor as retira com
//! `vela_tabs_poll`.

use crate::spin::SpinLock;
use alloc::collections::VecDeque;
use core::ffi::c_int;
use vela_tabs::{Action, TabManager, TabPolicy};

struct Tabs {
    mgr: TabManager,
    queue: VecDeque<Action>,
}

static TABS: SpinLock<Option<Tabs>> = SpinLock::new(None);

fn with<R>(f: impl FnOnce(&mut Tabs) -> R) -> R {
    let mut g = TABS.lock();
    let t = g.get_or_insert_with(|| Tabs { mgr: TabManager::new(TabPolicy::default()), queue: VecDeque::new() });
    f(t)
}

/// Acoes devolvidas por `vela_tabs_poll`.
pub const VELA_TAB_FREEZE: c_int = 1;
pub const VELA_TAB_THAW: c_int = 2;
pub const VELA_TAB_DISCARD: c_int = 3;
pub const VELA_TAB_RESTORE: c_int = 4;

/// Flags de `vela_tabs_set_info`.
pub const VELA_TABF_LOADING: c_int = 1;
pub const VELA_TABF_AUDIBLE: c_int = 2;
pub const VELA_TABF_FORM_DIRTY: c_int = 4;
pub const VELA_TABF_PINNED: c_int = 8;

/// Abre uma aba (ao lado da atual). `background` != 0: nao vira a ativa.
#[no_mangle]
pub extern "C" fn vela_tabs_open(background: c_int, now_ms: u64) -> u32 {
    with(|t| {
        let (id, acts) = t.mgr.open("", background != 0, now_ms);
        t.queue.extend(acts);
        id
    })
}

/// Traz uma aba para frente.
#[no_mangle]
pub extern "C" fn vela_tabs_activate(id: u32, now_ms: u64) {
    with(|t| {
        let acts = t.mgr.activate(id, now_ms);
        t.queue.extend(acts);
    })
}

/// Fecha uma aba; devolve a nova aba ativa (0 se nao sobrou nenhuma).
#[no_mangle]
pub extern "C" fn vela_tabs_close(id: u32, now_ms: u64) -> u32 {
    with(|t| {
        let acts = t.mgr.close(id, now_ms);
        t.queue.extend(acts);
        t.mgr.active().unwrap_or(0)
    })
}

/// Aba ativa (0 = nenhuma).
#[no_mangle]
pub extern "C" fn vela_tabs_active() -> u32 {
    with(|t| t.mgr.active().unwrap_or(0))
}

/// Posicao da aba na barra (0..), ou -1. A ordem e a do gerenciador:
/// abas abertas a partir de outra ficam logo depois dela.
#[no_mangle]
pub extern "C" fn vela_tabs_index(id: u32) -> c_int {
    with(|t| t.mgr.tabs().iter().position(|x| x.id == id).map_or(-1, |i| i as c_int))
}

/// Id da aba na posicao `i` (0 se nao existe).
#[no_mangle]
pub extern "C" fn vela_tabs_at(i: c_int) -> u32 {
    with(|t| if i < 0 { 0 } else { t.mgr.tabs().get(i as usize).map_or(0, |x| x.id) })
}

#[no_mangle]
pub extern "C" fn vela_tabs_count() -> c_int {
    with(|t| t.mgr.tabs().len() as c_int)
}

/// O motor informa memoria (bytes) e estado (`VELA_TABF_*`) da aba.
#[no_mangle]
pub extern "C" fn vela_tabs_set_info(id: u32, mem_bytes: u64, flags: c_int) {
    with(|t| {
        t.mgr.report_memory(id, mem_bytes);
        t.mgr.set_loading(id, flags & VELA_TABF_LOADING != 0);
        t.mgr.set_audible(id, flags & VELA_TABF_AUDIBLE != 0);
        t.mgr.set_form_dirty(id, flags & VELA_TABF_FORM_DIRTY != 0);
        t.mgr.set_pinned(id, flags & VELA_TABF_PINNED != 0);
    })
}

/// A aba descartada voltou a ter pagina (o motor terminou de restaurar).
#[no_mangle]
pub extern "C" fn vela_tabs_restored(id: u32) {
    with(|t| t.mgr.restored(id))
}

/// Politica periodica (chame a cada poucos segundos). `pressure` != 0:
/// o SO avisou de pouca memoria.
#[no_mangle]
pub extern "C" fn vela_tabs_tick(now_ms: u64, pressure: c_int) {
    with(|t| {
        let acts = t.mgr.tick(now_ms, pressure != 0);
        t.queue.extend(acts);
    })
}

/// Intervalo minimo de timers JS da aba em ms: 0 sem limite, -1 pausados.
#[no_mangle]
pub extern "C" fn vela_tabs_timer_ms(id: u32) -> i64 {
    with(|t| match t.mgr.timer_budget(id) {
        vela_tabs::TimerBudget::Unlimited => 0,
        vela_tabs::TimerBudget::Throttled(ms) => ms as i64,
        vela_tabs::TimerBudget::Paused => -1,
    })
}

/// Retira a proxima acao pendente: devolve 1 e preenche `id`/`action`,
/// ou 0 se nao ha nada.
///
/// # Safety
/// `id` e `action` sao ponteiros validos.
#[no_mangle]
pub unsafe extern "C" fn vela_tabs_poll(id: *mut u32, action: *mut c_int) -> c_int {
    if id.is_null() || action.is_null() {
        return 0;
    }
    match with(|t| t.queue.pop_front()) {
        Some(a) => {
            let (i, k) = match a {
                Action::Freeze(i) => (i, VELA_TAB_FREEZE),
                Action::Thaw(i) => (i, VELA_TAB_THAW),
                Action::Discard(i) => (i, VELA_TAB_DISCARD),
                Action::Restore(i) => (i, VELA_TAB_RESTORE),
            };
            *id = i;
            *action = k;
            1
        }
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drain() -> alloc::vec::Vec<(u32, c_int)> {
        let mut v = alloc::vec::Vec::new();
        let (mut i, mut a) = (0u32, 0 as c_int);
        while unsafe { vela_tabs_poll(&mut i, &mut a) } == 1 {
            v.push((i, a));
        }
        v
    }

    #[test]
    fn tabs_through_c_api() {
        let a = vela_tabs_open(0, 0);
        let b = vela_tabs_open(0, 1);
        let c = vela_tabs_open(1, 2); // em segundo plano
        assert_eq!(vela_tabs_active(), b);
        assert_eq!(vela_tabs_count(), 3);
        assert_eq!(vela_tabs_index(c), 2, "aberta depois de quem abriu");
        drain();
        vela_tabs_set_info(a, 10, 0);
        // 31 min depois: a (ociosa) e descartada, c tambem
        vela_tabs_tick(31 * 60_000, 0);
        let acts = drain();
        assert!(acts.contains(&(a, VELA_TAB_DISCARD)), "{acts:?}");
        vela_tabs_activate(a, 31 * 60_000 + 1);
        assert!(drain().contains(&(a, VELA_TAB_RESTORE)));
        assert_eq!(vela_tabs_close(a, 31 * 60_000 + 2), b, "volta para a vizinha");
        assert_eq!(vela_tabs_timer_ms(b), 0);
    }
}
