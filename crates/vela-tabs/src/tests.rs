use super::*;
use alloc::vec;

const MIN: u64 = 60_000;
const MB: u64 = 1024 * 1024;

fn mgr() -> TabManager {
    TabManager::new(TabPolicy { memory_budget: 500 * MB, ..TabPolicy::default() })
}

#[test]
fn background_tabs_freeze_then_discard() {
    let mut m = mgr();
    let (a, _) = m.open("https://a.com", false, 0);
    let (b, _) = m.open("https://b.com", false, 0);
    m.set_loading(a, false);
    assert_eq!(m.active(), Some(b));
    assert_eq!(m.timer_budget(a), TimerBudget::Throttled(1000));
    assert!(!m.should_render(a));

    assert_eq!(m.tick(4 * MIN, false), vec![]);
    assert_eq!(m.tick(5 * MIN, false), vec![Action::Freeze(a)]);
    assert_eq!(m.timer_budget(a), TimerBudget::Paused);
    assert_eq!(m.tick(30 * MIN, false), vec![Action::Discard(a)]);
    // voltar para a aba descartada recarrega
    assert_eq!(m.activate(a, 31 * MIN), vec![Action::Restore(a)]);
}

#[test]
fn protected_tabs_are_never_discarded() {
    let mut m = mgr();
    let (pinned, _) = m.open("https://fixa.com", false, 0);
    let (music, _) = m.open("https://musica.com", false, 0);
    let (form, _) = m.open("https://form.com", false, 0);
    let (_cur, _) = m.open("https://atual.com", false, 0);
    m.set_pinned(pinned, true);
    m.set_audible(music, true);
    m.set_form_dirty(form, true);
    for t in [pinned, music, form] {
        m.set_loading(t, false);
    }
    let acts = m.tick(60 * MIN, true);
    assert!(!acts.iter().any(|a| matches!(a, Action::Discard(_))), "{acts:?}");
    assert_eq!(m.timer_budget(music), TimerBudget::Unlimited);
}

#[test]
fn memory_budget_discards_least_recently_used() {
    let mut m = mgr();
    let (a, _) = m.open("https://a.com", false, 0);
    let (b, _) = m.open("https://b.com", false, 1);
    let (c, _) = m.open("https://c.com", false, 2);
    let (_d, _) = m.open("https://d.com", false, 3);
    for (t, mb) in [(a, 200), (b, 200), (c, 200)] {
        m.report_memory(t, mb * MB);
    }
    // 600 MB vivos > 500 MB: sai a menos recente (a)
    assert_eq!(m.tick(4, false), vec![Action::Discard(a)]);
    assert_eq!(m.live_memory(), 400 * MB);
    let _ = (b, c);
}

#[test]
fn closing_returns_to_opener_or_neighbor() {
    let mut m = mgr();
    let (a, _) = m.open("https://a.com", false, 0);
    let (b, _) = m.open("https://b.com", false, 0); // aberta por a
    let (c, _) = m.open("https://c.com", true, 0); // aberta por b, em segundo plano
    assert_eq!(m.tabs().iter().map(|t| t.id).collect::<Vec<_>>(), vec![a, b, c]);
    m.close(b, 1);
    assert_eq!(m.active(), Some(a), "volta para quem abriu");
    m.activate(c, 2);
    m.close(c, 3);
    assert_eq!(m.active(), Some(a));
    m.close(a, 4);
    assert_eq!(m.active(), None);
}

#[test]
fn session_restore_is_lazy() {
    let mut m = mgr();
    let snaps = vec![
        Snapshot { url: "https://1.com".into(), ..Default::default() },
        Snapshot { url: "https://2.com".into(), ..Default::default() },
        Snapshot { url: "https://3.com".into(), ..Default::default() },
    ];
    let acts = m.restore_session(snaps, 1, 0);
    assert_eq!(acts.len(), 1, "so a aba ativa carrega: {acts:?}");
    let live = m.tabs().iter().filter(|t| t.state != TabState::Discarded).count();
    assert_eq!(live, 1);
}

#[test]
fn max_live_tabs() {
    let mut m = TabManager::new(TabPolicy { max_live: 2, ..TabPolicy::default() });
    let (a, _) = m.open("https://a.com", false, 0);
    m.open("https://b.com", false, 1);
    let (_, acts) = m.open("https://c.com", false, 2);
    assert_eq!(acts, vec![Action::Discard(a)]);
}
