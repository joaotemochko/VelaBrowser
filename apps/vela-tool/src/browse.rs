//! `fetch`, `load` e `sites`: abre sites reais pelo caminho do navegador
//! (Shield + cookies cifrados + TLS) e confere se nada essencial quebrou.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use vela_cookies::{CookieJar, Policy};
use vela_net::{page, Client, NetError, Request};
use vela_shield::{Engine, ResourceType};
use vela_url::Url;

/// Sites usados por `vela-tool sites` (mistura de BR e internacionais,
/// paginas leves e pesadas, com e sem login).
pub const DEFAULT_SITES: &[&str] = &[
    "https://www.wikipedia.org/",
    "https://news.ycombinator.com/",
    "https://github.com/",
    "https://duckduckgo.com/html/?q=vela",
    "https://www.google.com/",
    "https://www.youtube.com/",
    "https://g1.globo.com/",
    "https://www.uol.com.br/",
    "https://www.mercadolivre.com.br/",
    "https://www.gov.br/",
    "https://stackoverflow.com/questions",
    "https://www.bbc.com/",
    "https://www.reddit.com/",
    "https://www.amazon.com.br/",
    "https://developer.mozilla.org/pt-BR/",
];

pub fn client() -> Client {
    // como o navegador: processo endurecido antes de qualquer rede
    vela_platform::harden::harden_process();
    let plat = vela_platform::native(None); // perfil efemero
    let key = plat.keys.load_or_create(plat.entropy).expect("entropia do SO");
    let jar = CookieJar::new_protected(&key, &plat, Policy::default());
    Client::new(jar, Engine::with_builtin(), plat.clock)
}

pub struct Outcome {
    pub url: String,
    pub rtype: ResourceType,
    pub third_party: bool,
    pub result: Result<(u16, usize), NetError>,
    pub ms: u128,
}

pub struct PageReport {
    pub url: String,
    pub doc: Result<vela_net::Response, NetError>,
    pub subs: Vec<Outcome>,
    pub elapsed: Duration,
}

impl PageReport {
    pub fn blocked(&self) -> impl Iterator<Item = &Outcome> {
        self.subs.iter().filter(|o| matches!(o.result, Err(NetError::Blocked(_))))
    }
    pub fn failed(&self) -> impl Iterator<Item = &Outcome> {
        self.subs.iter().filter(|o| match &o.result {
            Err(NetError::Blocked(_)) => false,
            Err(_) => true,
            Ok((st, _)) => *st >= 400,
        })
    }
    pub fn ok_count(&self) -> usize {
        self.subs.iter().filter(|o| matches!(o.result, Ok((st, _)) if st < 400)).count()
    }
    /// Recurso do proprio site barrado pelo Shield = sinal de pagina quebrada.
    pub fn first_party_blocked(&self) -> usize {
        self.blocked().filter(|o| !o.third_party).count()
    }
}

/// Abre a pagina e baixa os subrecursos em paralelo (ate `max_subs`).
pub fn load(client: &Client, url: &str, max_subs: usize) -> PageReport {
    let t0 = Instant::now();
    let doc = client.fetch(&Request::navigate(url));
    let mut subs = Vec::new();
    if let Ok(resp) = &doc {
        let is_html = resp.header("content-type").is_none_or(|c| c.contains("html"));
        if is_html && resp.status < 400 {
            let base = Url::parse(&resp.url).expect("URL final valida");
            let html = String::from_utf8_lossy(&resp.body);
            let found: Vec<_> = page::subresources(&html, &base).into_iter().take(max_subs).collect();
            let next = AtomicUsize::new(0);
            let results = std::sync::Mutex::new(Vec::new());
            std::thread::scope(|s| {
                for _ in 0..8 {
                    s.spawn(|| loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(sr) = found.get(i) else { break };
                        let u = sr.url.to_string();
                        let t = Instant::now();
                        let r = client.fetch(&Request::subresource(&u, &resp.url, sr.rtype)).map(|r| (r.status, r.body.len()));
                        let ms = t.elapsed().as_millis();
                        let third_party = !vela_url::same_site(&sr.url.host, &base.host);
                        results.lock().unwrap().push((i, Outcome { url: u, rtype: sr.rtype, third_party, result: r, ms }));
                    });
                }
            });
            let mut r = results.into_inner().unwrap();
            r.sort_by_key(|(i, _)| *i);
            subs = r.into_iter().map(|(_, o)| o).collect();
        }
    }
    PageReport { url: url.into(), doc, subs, elapsed: t0.elapsed() }
}

fn host(u: &str) -> String {
    Url::parse(u).map(|u| u.host).unwrap_or_default()
}

pub fn print_report(r: &PageReport, verbose: bool) {
    match &r.doc {
        Err(e) => println!("FALHOU    {}  {e}", r.url),
        Ok(d) => {
            println!(
                "{:<9} {}  -> HTTP {} {} ({} KB, {}, {} ms)",
                if d.status < 400 { "OK" } else { "HTTP-ERRO" },
                r.url,
                d.status,
                if d.redirects.is_empty() { String::new() } else { format!("via {} redirec. para {}", d.redirects.len(), d.url) },
                d.body.len() / 1024,
                d.tls_version.as_deref().unwrap_or("sem TLS"),
                r.elapsed.as_millis()
            );
            println!(
                "          subrecursos: {} ok, {} bloqueados (rastreadores), {} falharam | cookies: {} aceitos, {} recusados",
                r.ok_count(),
                r.blocked().count(),
                r.failed().count(),
                d.cookies_accepted,
                d.cookies_rejected
            );
            if r.first_party_blocked() > 0 {
                println!("          ATENCAO: {} recurso(s) do proprio site bloqueado(s)", r.first_party_blocked());
            }
            let mut hosts: Vec<String> = r.blocked().map(|o| host(&o.url)).collect();
            hosts.sort();
            hosts.dedup();
            if !hosts.is_empty() {
                println!("          bloqueados: {}", hosts.join(", "));
            }
            if verbose {
                for o in &r.subs {
                    let st = match &o.result {
                        Ok((s, n)) => format!("{s} {n}B"),
                        Err(e) => e.to_string(),
                    };
                    println!(
                        "            {:<11} {:<3} {:>6} ms  {}  [{st}]",
                        format!("{:?}", o.rtype),
                        if o.third_party { "3o" } else { "1o" },
                        o.ms,
                        o.url
                    );
                }
            } else {
                for o in r.failed().take(5) {
                    let st = match &o.result {
                        Ok((s, _)) => format!("HTTP {s}"),
                        Err(e) => e.to_string(),
                    };
                    println!("          falha: {} ({st})", o.url);
                }
            }
        }
    }
}

/// Teste de ida e volta de cookies num servidor real: o site grava um cookie
/// e depois mostra o que recebeu.
pub fn cookie_roundtrip(client: &Client) -> Result<String, String> {
    let r = client.fetch(&Request::navigate("https://httpbin.org/cookies/set?vela_teste=funcionou")).map_err(|e| e.to_string())?;
    let body = String::from_utf8_lossy(&r.body);
    if r.sent_cookies && body.contains("\"vela_teste\": \"funcionou\"") {
        Ok(format!("httpbin.org gravou o cookie e recebeu de volta no redirecionamento (HTTP {})", r.status))
    } else {
        Err(format!("cookie nao voltou: HTTP {} corpo {:.200}", r.status, body))
    }
}
