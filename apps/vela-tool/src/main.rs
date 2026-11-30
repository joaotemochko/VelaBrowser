//! vela-tool — ferramenta de desenvolvimento do Vela (Linux e Windows).
//!
//! ```text
//! vela-tool shield check <url> [--top <url>] [--type script|image|...] [--list arquivo]...
//! vela-tool shield lint <arquivo>...      estatisticas de listas EasyList/hosts
//! vela-tool clean <url>                   remove parametros de rastreamento
//! vela-tool cookies <dir-do-perfil>       lista os cookies do perfil (sem valores)
//! vela-tool fetch <url>                   um pedido (Shield + cookies + TLS)
//! vela-tool load <url> [-v]               abre a pagina e seus subrecursos
//! vela-tool sites [url...]                confere se os sites abrem sem quebrar
//! vela-tool security                      simula um backdoor lendo a memoria
//! ```

mod browse;
mod security;

use std::process::ExitCode;
use vela_cookies::{CookieJar, Policy};
use vela_shield::{Decision, Engine, Request, ResourceType};
use vela_url::Url;

const USAGE: &str = "uso:
  vela-tool shield check <url> [--top <url>] [--type <tipo>] [--list <arquivo>]...
  vela-tool shield lint <arquivo>...
  vela-tool clean <url>
  vela-tool cookies <dir-do-perfil>
  vela-tool fetch <url>
  vela-tool load <url> [-v] [--max N]
  vela-tool sites [--max N] [url...]
  vela-tool security

tipos: document subdocument stylesheet script image font media xhr websocket ping other";

fn rtype(s: &str) -> Option<ResourceType> {
    Some(match s {
        "document" => ResourceType::Document,
        "subdocument" | "frame" => ResourceType::Subdocument,
        "stylesheet" | "css" => ResourceType::Stylesheet,
        "script" => ResourceType::Script,
        "image" => ResourceType::Image,
        "font" => ResourceType::Font,
        "media" => ResourceType::Media,
        "xhr" | "fetch" => ResourceType::Xhr,
        "websocket" => ResourceType::WebSocket,
        "ping" => ResourceType::Ping,
        "other" => ResourceType::Other,
        _ => return None,
    })
}

fn fail(msg: &str) -> ExitCode {
    eprintln!("vela-tool: {msg}\n\n{USAGE}");
    ExitCode::from(2)
}

fn shield_check(args: &[String]) -> ExitCode {
    let Some(url) = args.first() else { return fail("falta a URL") };
    let mut top = url.clone();
    let mut ty = ResourceType::Script;
    let mut engine = Engine::with_builtin();
    let mut it = args[1..].iter();
    while let Some(a) = it.next() {
        match (a.as_str(), it.next()) {
            ("--top", Some(v)) => top = v.clone(),
            ("--type", Some(v)) => match rtype(v) {
                Some(t) => ty = t,
                None => return fail(&format!("tipo desconhecido: {v}")),
            },
            ("--list", Some(f)) => match std::fs::read_to_string(f) {
                Ok(t) => {
                    engine.add_list(&t);
                }
                Err(e) => return fail(&format!("{f}: {e}")),
            },
            _ => return fail(&format!("argumento invalido: {a}")),
        }
    }
    let (Ok(u), Ok(t)) = (Url::parse(url), Url::parse(&top)) else { return fail("URL invalida") };
    let req = Request { url, host: &u.host, top_host: &t.host, rtype: ty };
    match engine.check(&req) {
        Decision::Allow => println!("PERMITIDO  {url}"),
        Decision::Block(r) => println!("BLOQUEADO  {url}\n  regra: {r}"),
        Decision::Excepted(r) => println!("PERMITIDO  {url}\n  excecao: {r}"),
    }
    println!("  terceiro: {}  ({} regras carregadas)", if req.third_party() { "sim" } else { "nao" }, engine.rule_count());
    ExitCode::SUCCESS
}

fn shield_lint(files: &[String]) -> ExitCode {
    if files.is_empty() {
        return fail("falta o arquivo da lista");
    }
    for f in files {
        let text = match std::fs::read_to_string(f) {
            Ok(t) => t,
            Err(e) => return fail(&format!("{f}: {e}")),
        };
        let mut e = Engine::new();
        let st = e.add_list(&text);
        println!(
            "{f}: {} regras de rede, {} excecoes, {} cosmeticas ignoradas, {} nao suportadas",
            st.network, st.exceptions, st.cosmetic_skipped, st.unsupported_skipped
        );
    }
    ExitCode::SUCCESS
}

fn cookies(dir: &str) -> ExitCode {
    let path = std::path::Path::new(dir);
    if !path.join("master.key").exists() {
        return fail(&format!("{dir} nao e um perfil do Vela (sem master.key)"));
    }
    let plat = vela_platform::native(Some(path));
    let key = match plat.keys.load_or_create(plat.entropy) {
        Ok(k) => k,
        Err(e) => return fail(&format!("chave do perfil: {e}")),
    };
    let blob = match std::fs::read(path.join("cookies.vela")) {
        Ok(b) => b,
        Err(e) => return fail(&format!("cookies.vela: {e}")),
    };
    let mut jar = CookieJar::new(&key, plat.entropy, Policy::default());
    match jar.import(&blob, plat.clock.unix_time()) {
        Ok(n) => println!("{n} cookies persistentes (valores cifrados, nao exibidos)"),
        Err(e) => return fail(&format!("arquivo de cookies recusado: {e:?}")),
    }
    for c in jar.list() {
        let flags = [(c.secure, "Secure"), (c.http_only, "HttpOnly")].iter().filter(|f| f.0).map(|f| f.1).collect::<Vec<_>>().join(" ");
        let part = c.partition.map(|p| format!("  [terceiro em {p}]")).unwrap_or_default();
        println!("  {:<28} {}{}  {:?} {}{}", c.name, c.domain, c.path, c.same_site, flags, part);
    }
    ExitCode::SUCCESS
}

fn fetch(url: &str) -> ExitCode {
    let c = browse::client();
    match c.fetch(&vela_net::Request::navigate(url)) {
        Ok(r) => {
            for h in &r.redirects {
                println!("  -> {h}");
            }
            println!(
                "HTTP {} {}  ({} bytes, {}, {} ms)",
                r.status,
                r.url,
                r.body.len(),
                r.tls_version.as_deref().unwrap_or("sem TLS"),
                r.elapsed.as_millis()
            );
            for (k, v) in &r.headers {
                // valores de Set-Cookie sao segredos: so o nome
                let v = if k.eq_ignore_ascii_case("set-cookie") {
                    format!("{}=<oculto>", v.split('=').next().unwrap_or(""))
                } else {
                    v.clone()
                };
                println!("  {k}: {v}");
            }
            println!("cookies: {} aceitos, {} recusados", r.cookies_accepted, r.cookies_rejected);
            ExitCode::SUCCESS
        }
        Err(e) => {
            println!("FALHOU: {e}");
            ExitCode::FAILURE
        }
    }
}

fn opt_max(args: &[String]) -> (usize, Vec<String>, bool) {
    let mut max = 60;
    let mut rest = Vec::new();
    let mut verbose = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--max" => max = it.next().and_then(|v| v.parse().ok()).unwrap_or(max),
            "-v" | "--verbose" => verbose = true,
            _ => rest.push(a.clone()),
        }
    }
    (max, rest, verbose)
}

fn load(args: &[String]) -> ExitCode {
    let (max, urls, verbose) = opt_max(args);
    let Some(url) = urls.first() else { return fail("falta a URL") };
    let c = browse::client();
    let r = browse::load(&c, url, max);
    browse::print_report(&r, verbose);
    if r.doc.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn sites(args: &[String]) -> ExitCode {
    let (max, mut urls, verbose) = opt_max(args);
    if urls.is_empty() {
        urls = browse::DEFAULT_SITES.iter().map(|s| s.to_string()).collect();
    }
    let c = browse::client();
    let t0 = std::time::Instant::now();
    let reports: Vec<_> = std::thread::scope(|s| {
        let hs: Vec<_> = urls.iter().map(|u| s.spawn(|| browse::load(&c, u, max))).collect();
        hs.into_iter().map(|h| h.join().expect("thread")).collect()
    });
    for r in &reports {
        browse::print_report(r, verbose);
    }
    println!();
    match browse::cookie_roundtrip(&c) {
        Ok(m) => println!("cookies ida e volta: OK ({m})"),
        Err(e) => println!("cookies ida e volta: FALHOU ({e})"),
    }
    let opened = reports.iter().filter(|r| matches!(&r.doc, Ok(d) if d.status < 400)).count();
    let broken: Vec<&str> = reports.iter().filter(|r| r.first_party_blocked() > 0).map(|r| r.url.as_str()).collect();
    let blocked: usize = reports.iter().map(|r| r.blocked().count()).sum();
    let subs: usize = reports.iter().map(|r| r.subs.len()).sum();
    println!(
        "
{opened}/{} sites abriram | {subs} subrecursos, {blocked} rastreadores bloqueados | recursos proprios bloqueados em: {} | {:.1} s",
        reports.len(),
        if broken.is_empty() { "nenhum".to_string() } else { broken.join(", ") },
        t0.elapsed().as_secs_f32()
    );
    if broken.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["shield", "check", ..] => shield_check(&args[2..]),
        ["shield", "lint", ..] => shield_lint(&args[2..]),
        ["clean", url] => {
            match vela_shield::clean_url(url) {
                Some(c) => println!("{c}"),
                None => println!("{url}"),
            }
            ExitCode::SUCCESS
        }
        ["cookies", dir] => cookies(dir),
        ["fetch", url] => fetch(url),
        ["load", ..] => load(&args[1..]),
        ["sites", ..] => sites(&args[1..]),
        ["security"] => security::security(),
        ["__probe", ..] => security::probe(&args[1..]),
        ["-h"] | ["--help"] | [] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => fail("comando desconhecido"),
    }
}
