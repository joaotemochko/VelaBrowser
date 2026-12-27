//! Rede do Vela (Linux/Windows; no Pulsar quando houver `std` la).
//!
//! Todo pedido passa, nesta ordem, por:
//! 1. **Vela Shield**: rastreador nao recebe nem a conexao (vale para cada
//!    redirecionamento);
//! 2. **pote de cookies**: o cabecalho `Cookie:` e decifrado so na hora de
//!    montar o pedido, num buffer que se apaga sozinho;
//! 3. **TLS 1.3/1.2 com rustls** e raizes da Mozilla (`webpki-roots`); sem
//!    TLS nao ha cookie `Secure`.
//!
//! O cliente e sincrono (keep-alive, ate 6 conexoes por host, Happy Eyeballs) e
//! `Sync`: varios threads podem baixar ao mesmo tempo.

pub mod page;

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};
use vela_cookies::{Access, CookieJar, Request as CookieReq};
use vela_platform::Clock;
use vela_shield::{Decision, Engine, Request as ShieldReq, ResourceType};
use vela_url::{Scheme, Url};
use zeroize::Zeroizing;

const MAX_BODY: usize = 32 * 1024 * 1024;
const MAX_REDIRECTS: usize = 10;
/// Conexoes simultaneas por host (como Chrome e Firefox): evita rajadas que
/// os servidores tratam como abuso (HTTP 429).
pub const MAX_PER_HOST: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetError {
    /// O Shield recusou (regra que casou).
    Blocked(String),
    BadUrl(String),
    Dns(String),
    Connect(String),
    Tls(String),
    Http(String),
    Timeout,
    TooManyRedirects,
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetError::Blocked(r) => write!(f, "bloqueado pelo Shield ({r})"),
            NetError::BadUrl(u) => write!(f, "URL invalida: {u}"),
            NetError::Dns(h) => write!(f, "DNS: {h}"),
            NetError::Connect(e) => write!(f, "conexao: {e}"),
            NetError::Tls(e) => write!(f, "TLS: {e}"),
            NetError::Http(e) => write!(f, "HTTP: {e}"),
            NetError::Timeout => write!(f, "tempo esgotado"),
            NetError::TooManyRedirects => write!(f, "redirecionamentos demais"),
        }
    }
}

/// Um pedido.
#[derive(Debug, Clone)]
pub struct Request {
    pub url: String,
    pub method: String,
    /// Documento de topo da aba; `None` = este pedido e a navegacao.
    pub top_url: Option<String>,
    pub rtype: ResourceType,
    pub body: Option<Vec<u8>>,
    pub content_type: Option<String>,
}

impl Request {
    /// Navegacao de topo (GET).
    pub fn navigate(url: &str) -> Self {
        Self { url: url.into(), method: "GET".into(), top_url: None, rtype: ResourceType::Document, body: None, content_type: None }
    }
    /// Subrecurso de uma pagina.
    pub fn subresource(url: &str, top_url: &str, rtype: ResourceType) -> Self {
        Self { url: url.into(), method: "GET".into(), top_url: Some(top_url.into()), rtype, body: None, content_type: None }
    }
}

#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    /// URL final, depois dos redirecionamentos.
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub redirects: Vec<String>,
    /// Cookies aceitos / recusados pelo pote neste pedido (todos os saltos).
    pub cookies_accepted: usize,
    pub cookies_rejected: usize,
    /// Algum salto levou cabecalho `Cookie:`?
    pub sent_cookies: bool,
    pub tls_version: Option<String>,
    pub elapsed: Duration,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

pub struct Client {
    tls: Arc<rustls::ClientConfig>,
    jar: Mutex<CookieJar>,
    shield: RwLock<Engine>,
    clock: &'static dyn Clock,
    pub user_agent: String,
    pub timeout: Duration,
    per_host: Mutex<HashMap<String, usize>>,
    slot_free: Condvar,
    idle: Mutex<Vec<Idle>>,
    /// Pedidos recusados pelo Shield desde o inicio.
    pub blocked: std::sync::atomic::AtomicU64,
}

/// Vaga de conexao num host; devolvida ao sair de escopo.
struct HostSlot<'a> {
    client: &'a Client,
    host: String,
}

impl Drop for HostSlot<'_> {
    fn drop(&mut self) {
        let mut m = self.client.per_host.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = m.get_mut(&self.host) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.host);
            }
        }
        self.client.slot_free.notify_all();
    }
}

impl Client {
    fn host_slot(&self, host: &str) -> HostSlot<'_> {
        let mut m = self.per_host.lock().unwrap_or_else(|e| e.into_inner());
        while m.get(host).copied().unwrap_or(0) >= MAX_PER_HOST {
            m = self.slot_free.wait(m).unwrap_or_else(|e| e.into_inner());
        }
        *m.entry(host.to_string()).or_insert(0) += 1;
        HostSlot { client: self, host: host.to_string() }
    }

    pub fn new(jar: CookieJar, shield: Engine, clock: &'static dyn Clock) -> Self {
        let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut cfg = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("versoes padrao do rustls")
            .with_root_certificates(roots)
            .with_no_client_auth();
        cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
        Self {
            tls: Arc::new(cfg),
            jar: Mutex::new(jar),
            shield: RwLock::new(shield),
            clock,
            user_agent: default_user_agent(),
            timeout: Duration::from_secs(20),
            per_host: Mutex::new(HashMap::new()),
            slot_free: Condvar::new(),
            idle: Mutex::new(Vec::new()),
            blocked: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// Acesso ao pote (painel de cookies, persistencia).
    pub fn with_jar<R>(&self, f: impl FnOnce(&mut CookieJar) -> R) -> R {
        f(&mut self.jar.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn with_shield<R>(&self, f: impl FnOnce(&mut Engine) -> R) -> R {
        f(&mut self.shield.write().unwrap_or_else(|e| e.into_inner()))
    }

    /// O Shield bloquearia este pedido?
    pub fn shield_decision(&self, url: &Url, raw: &str, top_host: &str, rtype: ResourceType) -> Decision {
        let req = ShieldReq { url: raw, host: &url.host, top_host, rtype };
        self.shield.read().unwrap_or_else(|e| e.into_inner()).check(&req)
    }

    /// Executa o pedido, seguindo redirecionamentos.
    pub fn fetch(&self, req: &Request) -> Result<Response, NetError> {
        let t0 = Instant::now();
        let mut url = Url::parse(&req.url).map_err(|_| NetError::BadUrl(req.url.clone()))?;
        let mut method = req.method.clone();
        let mut body = req.body.clone();
        let mut redirects = Vec::new();
        let (mut accepted, mut rejected, mut sent) = (0, 0, false);
        loop {
            let raw = url.to_string();
            // na navegacao, o documento de topo e a propria URL (segue os saltos)
            let top = match (&req.top_url, req.rtype) {
                (_, ResourceType::Document) | (None, _) => url.clone(),
                (Some(t), _) => Url::parse(t).unwrap_or_else(|_| url.clone()),
            };
            if let Decision::Block(rule) = self.shield_decision(&url, &raw, &top.host, req.rtype) {
                self.blocked.fetch_add(1, Ordering::Relaxed);
                return Err(NetError::Blocked(rule));
            }
            let access =
                Access::Http { top_level_nav: req.rtype == ResourceType::Document, safe_method: method == "GET" || method == "HEAD" };
            let creq = CookieReq { url: &url, top_site: top.site(), access };
            let now = self.clock.unix_time();
            let cookie = self.with_jar(|j| j.get(&creq, now));
            sent |= !cookie.is_empty();

            let hop = self.one_hop(&url, &method, &cookie, body.as_deref(), req.content_type.as_deref())?;
            drop(cookie);

            let now = self.clock.unix_time();
            self.with_jar(|j| {
                for (k, v) in &hop.headers {
                    if k.eq_ignore_ascii_case("set-cookie") {
                        match j.set(&creq, v, now) {
                            Ok(()) => accepted += 1,
                            Err(_) => rejected += 1,
                        }
                    }
                }
            });

            let loc = hop.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("location")).map(|(_, v)| v.clone());
            if matches!(hop.status, 301 | 302 | 303 | 307 | 308) {
                if let Some(loc) = loc {
                    if redirects.len() >= MAX_REDIRECTS {
                        return Err(NetError::TooManyRedirects);
                    }
                    let next = vela_url::resolve(&url, &loc).ok_or_else(|| NetError::BadUrl(loc.clone()))?;
                    if hop.status == 303 || ((hop.status == 301 || hop.status == 302) && method == "POST") {
                        method = "GET".into();
                        body = None;
                    }
                    redirects.push(raw);
                    url = next;
                    continue;
                }
            }
            return Ok(Response {
                status: hop.status,
                url: url.to_string(),
                headers: hop.headers,
                body: hop.body,
                redirects,
                cookies_accepted: accepted,
                cookies_rejected: rejected,
                sent_cookies: sent,
                tls_version: hop.tls_version,
                elapsed: t0.elapsed(),
            });
        }
    }

    fn one_hop(&self, url: &Url, method: &str, cookie: &str, body: Option<&[u8]>, ctype: Option<&str>) -> Result<Hop, NetError> {
        // o pedido leva o cookie: buffer apagado ao sair
        let mut out = Zeroizing::new(Vec::with_capacity(512 + cookie.len()));
        let host_hdr = if url.port == url.scheme.default_port() { url.host.clone() } else { format!("{}:{}", url.host, url.port) };
        write!(
            &mut *out,
            "{method} {} HTTP/1.1\r\nHost: {host_hdr}\r\nUser-Agent: {}\r\n\
             Accept: text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8\r\n\
             Accept-Language: pt-BR,pt;q=0.9,en;q=0.8\r\nAccept-Encoding: gzip, deflate\r\n\
             Sec-GPC: 1\r\nConnection: keep-alive\r\n",
            url.path_and_query(),
            self.user_agent
        )
        .expect("escrita em memoria");
        if !cookie.is_empty() {
            out.extend_from_slice(b"Cookie: ");
            out.extend_from_slice(cookie.as_bytes());
            out.extend_from_slice(b"\r\n");
        }
        if let Some(b) = body {
            write!(&mut *out, "Content-Type: {}\r\nContent-Length: {}\r\n", ctype.unwrap_or("application/x-www-form-urlencoded"), b.len())
                .expect("escrita em memoria");
        }
        out.extend_from_slice(b"\r\n");
        if let Some(b) = body {
            out.extend_from_slice(b);
        }

        let _slot = self.host_slot(&url.host);
        let key = format!("{}://{}:{}", url.scheme.as_str(), url.host, url.port);
        let idempotent = method == "GET" || method == "HEAD";
        for attempt in 0..2 {
            // conexao ociosa do pool; se o servidor ja a fechou, tenta com uma nova
            let (mut conn, reused) = match self.take_idle(&key) {
                Some(c) if attempt == 0 => (c, true),
                _ => (self.open(url)?, false),
            };
            if let Err(e) = conn.write_all(&out).and_then(|_| conn.flush()) {
                if reused && idempotent {
                    continue;
                }
                return Err(io_err(e, conn.is_tls()));
            }
            match read_response(&mut conn, method == "HEAD") {
                Ok((mut hop, reusable)) => {
                    hop.tls_version = conn.tls_version();
                    if reusable {
                        self.put_idle(key, conn);
                    }
                    return Ok(hop);
                }
                Err(_) if reused && idempotent => continue,
                Err(e) => return Err(e),
            }
        }
        Err(NetError::Http("conexao reaproveitada falhou duas vezes".into()))
    }

    /// Nova conexao TCP (+ TLS).
    fn open(&self, url: &Url) -> Result<Conn, NetError> {
        let tcp = self.connect(url)?;
        if url.scheme == Scheme::Https || url.scheme == Scheme::Wss {
            let name = rustls::pki_types::ServerName::try_from(url.host.clone()).map_err(|_| NetError::BadUrl(url.host.clone()))?;
            let conn = rustls::ClientConnection::new(self.tls.clone(), name).map_err(|e| NetError::Tls(e.to_string()))?;
            Ok(Conn::Tls(Box::new(rustls::StreamOwned::new(conn, tcp))))
        } else {
            Ok(Conn::Plain(tcp))
        }
    }

    fn take_idle(&self, key: &str) -> Option<Conn> {
        let mut pool = self.idle.lock().unwrap_or_else(|e| e.into_inner());
        pool.retain(|c| c.since.elapsed() < IDLE_TIMEOUT);
        let i = pool.iter().rposition(|c| c.key == key)?;
        Some(pool.swap_remove(i).conn)
    }

    fn put_idle(&self, key: String, conn: Conn) {
        let mut pool = self.idle.lock().unwrap_or_else(|e| e.into_inner());
        if pool.len() >= MAX_IDLE {
            pool.remove(0);
        }
        pool.push(Idle { key, conn, since: Instant::now() });
    }

    /// Happy Eyeballs (RFC 8305): tenta os enderecos na ordem do SO,
    /// intercalando IPv6 e IPv4, um novo a cada 250 ms, e fica com o primeiro que conectar. Um
    /// endereco morto nao segura a pagina.
    fn connect(&self, url: &Url) -> Result<TcpStream, NetError> {
        let addrs: Vec<SocketAddr> =
            (url.host.as_str(), url.port).to_socket_addrs().map_err(|_| NetError::Dns(url.host.clone()))?.collect();
        // a primeira familia e a que o SO prefere (RFC 6724); depois alterna
        let prefer_v6 = addrs.first().is_some_and(|a| a.is_ipv6());
        let (pref, other): (Vec<_>, Vec<_>) = addrs.into_iter().partition(|a| a.is_ipv6() == prefer_v6);
        let mut order = Vec::new();
        let (mut ip, mut io) = (pref.into_iter(), other.into_iter());
        loop {
            match (ip.next(), io.next()) {
                (None, None) => break,
                (a, b) => order.extend(a.into_iter().chain(b)),
            }
        }
        if order.is_empty() {
            return Err(NetError::Dns(url.host.clone()));
        }
        let (tx, rx) = mpsc::channel();
        let done = Arc::new(AtomicBool::new(false));
        let timeout = self.timeout;
        let total = order.len();
        for (i, a) in order.into_iter().enumerate() {
            let (tx, done) = (tx.clone(), done.clone());
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(250 * i as u64));
                if done.load(Ordering::Acquire) {
                    return;
                }
                let _ = tx.send(TcpStream::connect_timeout(&a, timeout).map_err(|e| format!("{a}: {e}")));
            });
        }
        drop(tx);
        let mut last = NetError::Dns(url.host.clone());
        for _ in 0..total {
            match rx.recv_timeout(timeout + Duration::from_millis(250 * total as u64)) {
                Ok(Ok(s)) => {
                    done.store(true, Ordering::Release);
                    s.set_read_timeout(Some(self.timeout)).ok();
                    s.set_write_timeout(Some(self.timeout)).ok();
                    s.set_nodelay(true).ok();
                    return Ok(s);
                }
                Ok(Err(e)) => last = NetError::Connect(e),
                Err(_) => break,
            }
        }
        Err(last)
    }
}

/// Versao do Chrome anunciada (motor compativel com o que os sites esperam
/// de um navegador Chromium atual).
pub const CHROME_MAJOR: u32 = 142;

/// `navigator.platform` coerente com o User-Agent.
pub fn ua_platform() -> &'static str {
    if cfg!(windows) {
        "Win32"
    } else {
        "Linux x86_64"
    }
}

/// User-Agent no formato do Chrome (como Edge, Brave, Vivaldi): sites que
/// nao reconhecem o navegador servem versoes simplificadas ou quebradas, e
/// um UA igual ao da maioria ainda reduz a impressao digital do usuario.
/// O Pulsar OS se apresenta como Linux pelo mesmo motivo.
pub fn default_user_agent() -> String {
    let os = if cfg!(windows) { "Windows NT 10.0; Win64; x64" } else { "X11; Linux x86_64" };
    format!(
        "Mozilla/5.0 ({os}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{CHROME_MAJOR}.0.0.0 Safari/537.36 Vela/{}",
        env!("CARGO_PKG_VERSION")
    )
}

fn io_err(e: io::Error, tls: bool) -> NetError {
    match e.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => NetError::Timeout,
        _ if tls && e.get_ref().is_some_and(|i| i.is::<rustls::Error>()) => NetError::Tls(e.to_string()),
        _ => NetError::Connect(e.to_string()),
    }
}

/// Conexao aberta (TCP ou TLS sobre TCP).
enum Conn {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Conn {
    fn is_tls(&self) -> bool {
        matches!(self, Conn::Tls(_))
    }
    fn tls_version(&self) -> Option<String> {
        match self {
            Conn::Tls(t) => t.conn.protocol_version().map(|v| format!("{v:?}")),
            Conn::Plain(_) => None,
        }
    }
}

impl Read for Conn {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        match self {
            Conn::Plain(s) => s.read(b),
            Conn::Tls(s) => s.read(b),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        match self {
            Conn::Plain(s) => s.write(b),
            Conn::Tls(s) => s.write(b),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Conn::Plain(s) => s.flush(),
            Conn::Tls(s) => s.flush(),
        }
    }
}

struct Idle {
    key: String,
    conn: Conn,
    since: Instant,
}

/// Conexoes ociosas guardadas (keep-alive) e por quanto tempo.
const MAX_IDLE: usize = 48;
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

struct Hop {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    tls_version: Option<String>,
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

/// Le status, cabecalhos e corpo (Content-Length, chunked ou ate fechar).
fn read_response(s: &mut impl Read, head: bool) -> Result<(Hop, bool), NetError> {
    let mut buf = Vec::with_capacity(16 * 1024);
    let mut tmp = [0u8; 16 * 1024];
    let mut hdr_end = None;
    let mut framing = Framing::UntilClose;
    loop {
        if let Some(he) = hdr_end {
            if framing.complete(&buf[he..]) {
                break;
            }
        }
        let n = match s.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => n,
            // muitos servidores fecham o TLS sem close_notify
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(io_err(e, true)),
        };
        buf.extend_from_slice(&tmp[..n]);
        if buf.len() > MAX_BODY {
            return Err(NetError::Http("resposta grande demais".into()));
        }
        if hdr_end.is_none() {
            if let Some(i) = find(&buf, b"\r\n\r\n") {
                hdr_end = Some(i + 4);
                let (st, hs) = parse_head(&buf[..i])?;
                framing = if head || st == 204 || st == 304 || (100..200).contains(&st) {
                    Framing::Length(0)
                } else if hs.iter().any(|(k, v)| k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked"))
                {
                    Framing::Chunked
                } else if let Some(l) =
                    hs.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.trim().parse().ok())
                {
                    Framing::Length(l)
                } else {
                    Framing::UntilClose
                };
            }
        }
    }
    let he = hdr_end.ok_or_else(|| NetError::Http("resposta sem cabecalhos".into()))?;
    let (status, headers) = parse_head(&buf[..he - 4])?;
    let mut body = buf[he..].to_vec();
    let close = headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("connection") && v.to_ascii_lowercase().contains("close"));
    let mut reusable = !close;
    match framing {
        Framing::Chunked => body = dechunk(&body).ok_or_else(|| NetError::Http("chunked invalido".into()))?,
        Framing::Length(l) => {
            if body.len() < l {
                return Err(NetError::Http(format!("corpo incompleto ({} de {l} bytes)", body.len())));
            }
            reusable &= body.len() == l; // bytes sobrando: nao confiar na conexao
            body.truncate(l);
        }
        Framing::UntilClose => reusable = false,
    }
    if let Some(enc) = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-encoding")).map(|(_, v)| v.to_ascii_lowercase()) {
        if !body.is_empty() {
            body = decode(&body, enc.trim()).ok_or_else(|| NetError::Http(format!("Content-Encoding {enc} invalido")))?;
        }
    }
    Ok((Hop { status, headers, body, tls_version: None }, reusable))
}

enum Framing {
    Length(usize),
    Chunked,
    UntilClose,
}

impl Framing {
    fn complete(&self, body: &[u8]) -> bool {
        match self {
            Framing::Length(l) => body.len() >= *l,
            Framing::Chunked => body.ends_with(b"0\r\n\r\n") && dechunk(body).is_some(),
            Framing::UntilClose => false,
        }
    }
}

fn parse_head(h: &[u8]) -> Result<(u16, Vec<(String, String)>), NetError> {
    let text = String::from_utf8_lossy(h);
    let mut lines = text.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse::<u16>().ok())
        .filter(|_| status_line.starts_with("HTTP/"))
        .ok_or_else(|| NetError::Http(format!("linha de status invalida: {status_line:.60}")))?;
    let headers = lines.filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))).collect();
    Ok((status, headers))
}

fn dechunk(b: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    loop {
        let line_end = i + find(&b[i..], b"\r\n")?;
        let size_txt = std::str::from_utf8(&b[i..line_end]).ok()?;
        let size = usize::from_str_radix(size_txt.split(';').next()?.trim(), 16).ok()?;
        i = line_end + 2;
        if size == 0 {
            return Some(out);
        }
        if i + size + 2 > b.len() {
            return None;
        }
        out.extend_from_slice(&b[i..i + size]);
        i += size + 2;
    }
}

fn decode(body: &[u8], enc: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let ok = match enc {
        "gzip" | "x-gzip" => flate2::read::MultiGzDecoder::new(body).read_to_end(&mut out).is_ok(),
        // "deflate" na pratica vem com ou sem o envelope zlib
        "deflate" => {
            flate2::read::ZlibDecoder::new(body).read_to_end(&mut out).is_ok() || {
                out.clear();
                flate2::read::DeflateDecoder::new(body).read_to_end(&mut out).is_ok()
            }
        }
        "identity" | "" => {
            out.extend_from_slice(body);
            true
        }
        _ => false,
    };
    ok.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chunked_gzip_response() {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(b"<html>ola</html>").unwrap();
        let z = gz.finish().unwrap();
        let mut raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Encoding: gzip\r\nSet-Cookie: a=1\r\n\r\n".to_vec();
        let (a, b) = z.split_at(5);
        for part in [a, b] {
            raw.extend_from_slice(format!("{:x}\r\n", part.len()).as_bytes());
            raw.extend_from_slice(part);
            raw.extend_from_slice(b"\r\n");
        }
        raw.extend_from_slice(b"0\r\n\r\n");
        let (hop, reusable) = read_response(&mut &raw[..], false).unwrap();
        assert!(reusable);
        assert_eq!(hop.status, 200);
        assert_eq!(hop.body, b"<html>ola</html>");
        assert_eq!(hop.headers.iter().filter(|(k, _)| k == "Set-Cookie").count(), 1);
    }

    #[test]
    fn content_length_and_head() {
        let raw = b"HTTP/1.1 301 Moved\r\nLocation: /x\r\nContent-Length: 3\r\n\r\nabcEXTRA";
        let (hop, reusable) = read_response(&mut &raw[..], false).unwrap();
        assert_eq!((hop.status, hop.body.as_slice()), (301, &b"abc"[..]));
        assert!(!reusable, "bytes alem do Content-Length");
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 999\r\n\r\n";
        assert_eq!(read_response(&mut &raw[..], true).unwrap().0.body.len(), 0);
        let raw = b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 1\r\n\r\nx";
        assert!(!read_response(&mut &raw[..], false).unwrap().1);
        assert!(read_response(&mut &b"lixo\r\n\r\n"[..], false).is_err());
    }
}
