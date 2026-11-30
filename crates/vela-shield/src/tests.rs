use super::*;

fn req<'a>(url: &'a str, top: &'a str, rtype: ResourceType) -> Request<'a> {
    let host = url.split("://").nth(1).unwrap().split(['/', '?', ':']).next().unwrap();
    Request { url, host, top_host: top, rtype }
}

fn engine(list: &str) -> Engine {
    let mut e = Engine::new();
    e.add_list(list);
    e
}

#[test]
fn host_rules_block_subdomains_only_on_label_boundary() {
    let e = engine("||tracker.com^");
    assert!(e.check(&req("https://tracker.com/x.js", "site.com", ResourceType::Script)).blocked());
    assert!(e.check(&req("https://cdn.tracker.com/x.js", "site.com", ResourceType::Script)).blocked());
    assert!(!e.check(&req("https://nottracker.com/x.js", "site.com", ResourceType::Script)).blocked());
    assert!(!e.check(&req("https://tracker.com.br/x.js", "site.com", ResourceType::Script)).blocked());
}

#[test]
fn top_document_not_blocked_without_document_option() {
    let e = engine("||tracker.com^\n||evil.com^$document");
    assert!(!e.check(&req("https://tracker.com/", "tracker.com", ResourceType::Document)).blocked());
    assert!(e.check(&req("https://evil.com/", "evil.com", ResourceType::Document)).blocked());
}

#[test]
fn third_party_and_types() {
    let e = engine("||cdn.net^$third-party,script\n/ads/banner$image");
    assert!(e.check(&req("https://cdn.net/a.js", "site.com", ResourceType::Script)).blocked());
    assert!(!e.check(&req("https://cdn.net/a.js", "cdn.net", ResourceType::Script)).blocked());
    assert!(!e.check(&req("https://cdn.net/a.css", "site.com", ResourceType::Stylesheet)).blocked());
    assert!(e.check(&req("https://x.com/ads/banner.png", "x.com", ResourceType::Image)).blocked());
    assert!(!e.check(&req("https://x.com/ads/banner.png", "x.com", ResourceType::Script)).blocked());
}

#[test]
fn wildcards_separators_and_anchors() {
    let e = engine("||connect.facebook.net^*/fbevents.js\n|https://bad.example/\nend.js|");
    assert!(e.check(&req("https://connect.facebook.net/en_US/fbevents.js", "loja.com", ResourceType::Script)).blocked());
    assert!(!e.check(&req("https://connect.facebook.net/en_US/sdk.js", "loja.com", ResourceType::Script)).blocked());
    assert!(e.check(&req("https://bad.example/x", "a.com", ResourceType::Image)).blocked());
    assert!(!e.check(&req("http://bad.example/x", "a.com", ResourceType::Image)).blocked());
    assert!(e.check(&req("https://a.com/end.js", "a.com", ResourceType::Script)).blocked());
    assert!(!e.check(&req("https://a.com/end.js?v=2", "a.com", ResourceType::Script)).blocked());
}

#[test]
fn exceptions_and_important() {
    let e = engine("||ads.com^\n@@||ads.com/ok/\n||must.com^$important\n@@||must.com^");
    assert!(e.check(&req("https://ads.com/x", "s.com", ResourceType::Image)).blocked());
    assert!(matches!(e.check(&req("https://ads.com/ok/x", "s.com", ResourceType::Image)), Decision::Excepted(_)));
    assert!(e.check(&req("https://must.com/x", "s.com", ResourceType::Image)).blocked());
}

#[test]
fn document_exception_whitelists_page() {
    let e = engine("||ads.com^\n@@||meusite.com^$document");
    assert!(!e.check(&req("https://ads.com/x", "meusite.com", ResourceType::Script)).blocked());
    assert!(e.check(&req("https://ads.com/x", "outro.com", ResourceType::Script)).blocked());
}

#[test]
fn domain_option() {
    let e = engine("/widget.js$domain=a.com|~sub.a.com");
    assert!(e.check(&req("https://cdn.x/widget.js", "www.a.com", ResourceType::Script)).blocked());
    assert!(!e.check(&req("https://cdn.x/widget.js", "sub.a.com", ResourceType::Script)).blocked());
    assert!(!e.check(&req("https://cdn.x/widget.js", "b.com", ResourceType::Script)).blocked());
}

#[test]
fn hosts_files_comments_cosmetic_and_unsupported() {
    let mut e = Engine::new();
    let st = e.add_list("# hosts\n0.0.0.0 tracker.io\n127.0.0.1 localhost\n! comentario\nsite.com##.anuncio\n/regex.*/\n||x.com^$redirect=noop.js\n||ok.com^$popup");
    assert_eq!(st.network, 1);
    assert_eq!(st.cosmetic_skipped, 1);
    assert_eq!(st.unsupported_skipped, 3);
    assert!(e.check(&req("https://a.tracker.io/p", "site.com", ResourceType::Xhr)).blocked());
}

#[test]
fn builtin_list_loads_and_blocks_common_trackers() {
    let mut e = Engine::new();
    let st = e.add_list(BUILTIN_LIST);
    assert!(st.network > 100, "{st:?}");
    assert_eq!(st.unsupported_skipped, 0, "toda regra embutida deve ser entendida");
    for u in [
        "https://www.google-analytics.com/analytics.js",
        "https://securepubads.g.doubleclick.net/tag/js/gpt.js",
        "https://static.hotjar.com/c/hotjar-123.js",
        "https://connect.facebook.net/pt_BR/fbevents.js",
    ] {
        assert!(e.check(&req(u, "noticias.com.br", ResourceType::Script)).blocked(), "{u}");
    }
    assert!(!e.check(&req("https://cdn.jsdelivr.net/npm/react.js", "noticias.com.br", ResourceType::Script)).blocked());
    assert!(!e.check(&req("https://noticias.com.br/app.js", "noticias.com.br", ResourceType::Script)).blocked());
}

#[test]
fn pause_per_site_and_disable() {
    let mut e = engine("||t.com^");
    e.set_paused("quebrado.com", true);
    assert!(!e.check(&req("https://t.com/x", "www.quebrado.com", ResourceType::Script)).blocked());
    assert!(e.check(&req("https://t.com/x", "outro.com", ResourceType::Script)).blocked());
    e.set_enabled(false);
    assert!(!e.check(&req("https://t.com/x", "outro.com", ResourceType::Script)).blocked());
}

#[test]
fn index_scales() {
    // 20 mil regras: o pedido continua testando so as candidatas
    let mut list = String::new();
    for i in 0..20000 {
        list.push_str(&alloc::format!("||rastreador{i}.com^\n/caminho{i}/pixel\n"));
    }
    let e = engine(&list);
    assert!(e.check(&req("https://rastreador19999.com/a", "s.com", ResourceType::Image)).blocked());
    assert!(e.check(&req("https://x.com/caminho777/pixel.gif", "s.com", ResourceType::Image)).blocked());
    assert!(!e.check(&req("https://x.com/caminho777/outro.gif", "s.com", ResourceType::Image)).blocked());
    assert!(e.block.generic.is_empty());
}
