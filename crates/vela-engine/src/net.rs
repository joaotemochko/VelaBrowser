//! Paralelismo e rede do motor (porte de work.c + net.c, sobre vela-net).
//!
//! Threads:
//! - principal: interface, DOM, JavaScript, estilo, layout e pintura;
//! - pool de rede/trabalho: baixa (vela-net: Shield, cookies cifrados, TLS)
//!   e ja faz o trabalho pesado sem estado compartilhado (decodificar
//!   imagens, fontes, rasterizar SVG).
//!
//! Cada tarefa tem duas etapas: `work` roda num worker (precisa ser `Send`)
//! e `done` volta para a thread principal em [`pump`], a unica que mexe no
//! DOM. Os `done` ficam numa tabela da thread principal (podem segurar `Rc`).
//! A geracao (`gen`) de cada aba permite descartar pedidos velhos na fila.

use std::any::Any;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};

pub use vela_net::{Client, NetError, Request, Response};
pub use vela_shield::ResourceType;

/// Resultado de um download (o corpo ja descomprimido pelo vela-net).
#[derive(Debug, Clone, Default)]
pub struct Resp {
    pub status: u16,
    pub url: String,
    pub ctype: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub err: String,
}
impl Resp {
    pub fn ok(&self) -> bool {
        self.err.is_empty() && self.status != 0
    }
    pub fn header(&self, n: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v.as_str())
    }
    pub fn text(&self) -> String {
        let latin1 = self.ctype.to_ascii_lowercase().contains("iso-8859") || self.ctype.to_ascii_lowercase().contains("windows-125");
        crate::util::decode_text(&self.body, latin1)
    }
}

/// Um pedido para o pool.
#[derive(Clone, Debug)]
pub struct Fetch {
    pub url: String,
    pub method: String,
    pub body: Option<Vec<u8>>,
    pub ctype: Option<String>,
    pub top: Option<String>,
    pub rtype: ResourceType,
}
impl Fetch {
    pub fn get(url: &str, top: Option<&str>, rtype: ResourceType) -> Fetch {
        Fetch { url: url.into(), method: "GET".into(), body: None, ctype: None, top: top.map(Into::into), rtype }
    }
}

type Job = Box<dyn FnOnce() -> Box<dyn Any + Send> + Send>;
struct Queued {
    id: u64,
    gen_slot: Option<(usize, u32)>,
    job: Job,
}
struct Queues {
    hi: VecDeque<Queued>,
    lo: VecDeque<Queued>,
}
/// (id da tarefa, resultado; None = cancelada ou panico)
type Delivered = (u64, Option<Box<dyn Any + Send>>);
struct Pool {
    q: Mutex<Queues>,
    cv: Condvar,
    tx: Mutex<Sender<Delivered>>,
}

static CLIENT: RwLock<Option<Arc<Client>>> = RwLock::new(None);
static POOL: OnceLock<Pool> = OnceLock::new();
static RX: Mutex<Option<Receiver<Delivered>>> = Mutex::new(None);
static WAKER: RwLock<Option<Box<dyn Fn() + Send + Sync>>> = RwLock::new(None);
static OUTSTANDING: AtomicUsize = AtomicUsize::new(0);
/// Geracoes por "dono" (aba): pedidos de uma geracao velha nao rodam.
static GENS: [AtomicU32; 256] = [const { AtomicU32::new(0) }; 256];

const WORKERS: usize = 8;

type Done = Box<dyn FnOnce(Option<Box<dyn Any + Send>>)>;
thread_local! {
    static DONE: RefCell<HashMap<u64, Done>> = RefCell::new(HashMap::new());
    static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
}

/// Instala o cliente HTTP (perfil, pote de cookies, Shield).
pub fn set_client(c: Arc<Client>) {
    *CLIENT.write().unwrap_or_else(|e| e.into_inner()) = Some(c);
}
pub fn client() -> Option<Arc<Client>> {
    CLIENT.read().unwrap_or_else(|e| e.into_inner()).clone()
}
/// Chamado (de qualquer thread) quando ha entrega pronta: acorda o laco da janela.
pub fn set_waker(f: Box<dyn Fn() + Send + Sync>) {
    *WAKER.write().unwrap_or_else(|e| e.into_inner()) = Some(f);
}
fn wake() {
    if let Some(w) = WAKER.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
        w();
    }
}

fn pool() -> &'static Pool {
    POOL.get_or_init(|| {
        let (tx, rx) = channel();
        *RX.lock().unwrap_or_else(|e| e.into_inner()) = Some(rx);
        let p = Pool { q: Mutex::new(Queues { hi: VecDeque::new(), lo: VecDeque::new() }), cv: Condvar::new(), tx: Mutex::new(tx) };
        for i in 0..WORKERS {
            std::thread::Builder::new().name(format!("vela-w{i}")).stack_size(4 << 20).spawn(worker).expect("thread de trabalho");
        }
        p
    })
}

fn worker() {
    let p = pool();
    let tx = p.tx.lock().unwrap_or_else(|e| e.into_inner()).clone();
    loop {
        let job = {
            let mut q = p.q.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(j) = q.hi.pop_front().or_else(|| q.lo.pop_front()) {
                    break j;
                }
                q = p.cv.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };
        let stale = job.gen_slot.is_some_and(|(s, g)| GENS[s].load(Ordering::Acquire) != g);
        let out = if stale {
            None
        } else {
            // um panico numa tarefa (decodificador) nao derruba o navegador
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(job.job)).ok()
        };
        let _ = tx.send((job.id, out));
        wake();
    }
}

/// Dono (aba) de pedidos: `cancel` descarta os que ainda estao na fila.
#[derive(Clone, Copy, Debug)]
pub struct Owner(pub usize);
impl Owner {
    pub fn gen(self) -> u32 {
        GENS[self.0 % 256].load(Ordering::Acquire)
    }
    pub fn cancel(self) {
        GENS[self.0 % 256].fetch_add(1, Ordering::AcqRel);
    }
}

/// `work` num worker, depois `done` na thread principal (em [`pump`]).
/// `done` recebe None se a tarefa foi cancelada ou entrou em panico.
pub fn spawn<T: Send + 'static>(
    hi: bool,
    owner: Option<Owner>,
    work: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(Option<T>) + 'static,
) {
    let id = NEXT.with(|n| {
        let v = n.get();
        n.set(v + 1);
        v
    });
    DONE.with(|d| {
        d.borrow_mut().insert(id, Box::new(move |r: Option<Box<dyn Any + Send>>| done(r.and_then(|b| b.downcast::<T>().ok()).map(|b| *b))))
    });
    OUTSTANDING.fetch_add(1, Ordering::AcqRel);
    let p = pool();
    let q = Queued { id, gen_slot: owner.map(|o| (o.0 % 256, o.gen())), job: Box::new(move || Box::new(work()) as Box<dyn Any + Send>) };
    let mut qs = p.q.lock().unwrap_or_else(|e| e.into_inner());
    if hi {
        qs.hi.push_back(q)
    } else {
        qs.lo.push_back(q)
    }
    drop(qs);
    p.cv.notify_one();
}

/// Download sincrono (thread atual).
pub fn fetch_blocking(f: &Fetch) -> Resp {
    let mut r = Resp { url: f.url.clone(), ..Default::default() };
    if let Some((mime, body)) = crate::util::data_url(&f.url) {
        r.status = 200;
        r.ctype = mime;
        r.body = body;
        return r;
    }
    let Some(c) = client() else {
        r.err = "rede indisponivel".into();
        return r;
    };
    let req = Request {
        url: f.url.clone(),
        method: f.method.clone(),
        top_url: f.top.clone(),
        rtype: f.rtype,
        body: f.body.clone(),
        content_type: f.ctype.clone(),
    };
    match c.fetch(&req) {
        Ok(resp) => {
            r.status = resp.status;
            r.ctype = resp.header("content-type").unwrap_or("").to_string();
            r.url = resp.url;
            r.headers = resp.headers;
            r.body = resp.body;
        }
        Err(e) => r.err = e.to_string(),
    }
    r
}

/// Baixa no pool; `work` processa a resposta no worker; `done` na principal.
pub fn fetch<T: Send + 'static>(
    f: Fetch,
    hi: bool,
    owner: Option<Owner>,
    work: impl FnOnce(Resp) -> T + Send + 'static,
    done: impl FnOnce(Option<T>) + 'static,
) {
    spawn(hi, owner, move || work(fetch_blocking(&f)), done);
}

/// Thread principal: entrega o que ficou pronto. Devolve quantas entregas.
pub fn pump() -> usize {
    let got: Vec<_> = {
        let g = RX.lock().unwrap_or_else(|e| e.into_inner());
        match g.as_ref() {
            Some(rx) => rx.try_iter().collect(),
            None => return 0,
        }
    };
    let n = got.len();
    for (id, out) in got {
        OUTSTANDING.fetch_sub(1, Ordering::AcqRel);
        if let Some(d) = DONE.with(|d| d.borrow_mut().remove(&id)) {
            d(out);
        }
    }
    n
}

/// Ha tarefas ainda nao entregues?
pub fn busy() -> bool {
    OUTSTANDING.load(Ordering::Acquire) != 0
}

/// Espera (bloqueando) ate tudo ser entregue ou `ms` passar (testes, captura).
pub fn drain(ms: u64) {
    let t0 = std::time::Instant::now();
    while busy() && t0.elapsed().as_millis() < ms as u128 {
        if pump() == 0 {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    pump();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;
    #[test]
    fn spawn_and_pump() {
        let got = Rc::new(RefCell::new(Vec::new()));
        for i in 0..20 {
            let g = got.clone();
            spawn(i % 2 == 0, None, move || i * 2, move |r| g.borrow_mut().push(r.unwrap()));
        }
        let g = got.clone();
        fetch(
            Fetch::get("data:,oi", None, ResourceType::Other),
            true,
            None,
            |r| r.body,
            move |b| g.borrow_mut().push(b.unwrap().len() as i32 * 1000),
        );
        drain(5000);
        let mut v = got.borrow().clone();
        v.sort();
        assert_eq!(v.len(), 21);
        assert_eq!(v[20], 2000);
    }
}
