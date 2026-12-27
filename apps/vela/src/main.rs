//! Vela — navegador com bloqueio de rastreadores e cookies de sessao cifrados.
//!
//! vela [endereco] [--privado] [--console] [--log arquivo]
//!      [--captura arquivo.bmp|.png] [--espera ms] [--rolar px]
//!
//! A janela e do winit e o quadro (desenhado todo em software pelo motor)
//! vai para ela pelo softbuffer: nenhum driver de GPU de terceiros e
//! carregado, o que mantem valida a politica "so DLLs da Microsoft" do
//! processo endurecido.

mod browser;
mod core;
mod host;
mod page;

use browser::{Browser, KeyEv, Menu, K};
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use vela_engine::net;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalSize};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{Window, WindowId};

#[derive(Default)]
struct Opts {
    url: Option<String>,
    private: bool,
    console: bool,
    log: Option<PathBuf>,
    shot: Option<PathBuf>,
    wait: u64,
    scroll: i32,
}

fn parse_args() -> Opts {
    let mut o = Opts { wait: 25000, ..Default::default() };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--privado" => o.private = true,
            "--console" => o.console = true,
            "--log" => o.log = it.next().map(PathBuf::from),
            "--captura" => o.shot = it.next().map(PathBuf::from),
            "--espera" => o.wait = it.next().and_then(|v| v.parse().ok()).unwrap_or(o.wait),
            "--rolar" => o.scroll = it.next().and_then(|v| v.parse().ok()).unwrap_or(0),
            s if !s.starts_with('-') => o.url = Some(s.to_string()),
            s => eprintln!("[vela] opcao desconhecida: {s}"),
        }
    }
    o
}

// ------------------------------------------------------------ console/log
#[cfg(windows)]
fn attach_console() {
    use windows_sys::Win32::System::Console::{AllocConsole, AttachConsole, ATTACH_PARENT_PROCESS};
    // SAFETY: chamadas Win32 sem ponteiros.
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            AllocConsole();
        }
    }
}
#[cfg(not(windows))]
fn attach_console() {}

/// stdout (todos os println! do motor) vai para o arquivo
fn redirect_stdout(p: &std::path::Path) -> bool {
    let Ok(f) = std::fs::File::create(p) else { return false };
    #[cfg(windows)]
    {
        use std::os::windows::io::IntoRawHandle;
        use windows_sys::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
        let h = f.into_raw_handle();
        // SAFETY: handle valido, de propriedade do processo ate o fim.
        unsafe { SetStdHandle(STD_OUTPUT_HANDLE, h as _) != 0 && SetStdHandle(STD_ERROR_HANDLE, h as _) != 0 }
    }
    #[cfg(unix)]
    {
        use std::os::unix::io::IntoRawFd;
        let fd = f.into_raw_fd();
        // SAFETY: descritores validos.
        unsafe { libc::dup2(fd, 1) >= 0 && libc::dup2(fd, 2) >= 0 }
    }
}

#[cfg(windows)]
fn message(title: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};
    let w = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (t, x) = (w(title), w(text));
    // SAFETY: strings UTF-16 terminadas em zero.
    unsafe { MessageBoxW(std::ptr::null_mut(), x.as_ptr(), t.as_ptr(), MB_OK | MB_ICONINFORMATION) };
}
#[cfg(not(windows))]
fn message(title: &str, text: &str) {
    eprintln!("[{title}] {text}");
}

/// falha: mensagem e pilha no log (o processo endurecido nao gera dump)
fn crash_handler() {
    std::panic::set_hook(Box::new(|info| {
        println!("[vela] FALHA: {info}");
        println!("{}", std::backtrace::Backtrace::force_capture());
        eprintln!("[vela] FALHA: {info}");
    }));
}

// ------------------------------------------------------------- captura
fn save_shot(b: &Browser, p: &std::path::Path) -> bool {
    let (w, h) = (b.g.w as u32, b.g.h as u32);
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if ext == "png" {
        let mut v = Vec::with_capacity((w * h * 3) as usize);
        for px in &b.frame {
            v.extend_from_slice(&[(px >> 16) as u8, (px >> 8) as u8, *px as u8]);
        }
        return image::save_buffer(p, &v, w, h, image::ExtendedColorType::Rgb8).is_ok();
    }
    // BMP 24 bits, de baixo para cima
    let row = (w * 3).div_ceil(4) * 4;
    let size = 54 + row * h;
    let mut o = Vec::with_capacity(size as usize);
    o.extend_from_slice(b"BM");
    o.extend_from_slice(&size.to_le_bytes());
    o.extend_from_slice(&[0; 4]);
    o.extend_from_slice(&54u32.to_le_bytes());
    o.extend_from_slice(&40u32.to_le_bytes());
    o.extend_from_slice(&(w as i32).to_le_bytes());
    o.extend_from_slice(&(h as i32).to_le_bytes());
    o.extend_from_slice(&1u16.to_le_bytes());
    o.extend_from_slice(&24u16.to_le_bytes());
    o.extend_from_slice(&[0; 24]);
    for y in (0..h).rev() {
        let start = o.len();
        for x in 0..w {
            let px = b.frame[(y * w + x) as usize];
            o.extend_from_slice(&[px as u8, (px >> 8) as u8, (px >> 16) as u8]);
        }
        o.resize(start + row as usize, 0);
    }
    std::fs::write(p, o).is_ok()
}

/// Modo captura (testes): sem janela; a pagina carregada e parada por
/// 1,5 s (ou o tempo esgotado) vira imagem.
fn capture(mut b: Browser, o: &Opts) -> ExitCode {
    let shot = o.shot.clone().unwrap();
    match &o.url {
        Some(u) => b.tab_new(Some(&vela_engine::url::from_input(u)), false),
        None => b.tab_new(None, false),
    }
    let t0 = Instant::now();
    let mut idle_since: Option<Instant> = None;
    loop {
        let s = b.step();
        let settled = b.settled();
        if !settled {
            idle_since = None;
        } else if idle_since.is_none() {
            idle_since = Some(Instant::now());
        }
        let quiet = idle_since.is_some_and(|t| t.elapsed() > Duration::from_millis(1500));
        if quiet || t0.elapsed() > Duration::from_millis(o.wait) {
            if o.scroll > 0 {
                b.scroll_to(o.scroll);
            }
            b.draw();
            let ok = save_shot(&b, &shot);
            if let Ok(p) = std::env::var("VELA_DUMP_BOXES") {
                if let Some(h) = b.dump_boxes() {
                    let _ = std::fs::write(p, h);
                }
            }
            if let Ok(p) = std::env::var("VELA_DUMP_HTML") {
                if let Some(h) = b.dump_html() {
                    let _ = std::fs::write(p, h);
                }
            }
            println!(
                "[vela] captura {}: {} ({})",
                if ok { "salva" } else { "FALHOU" },
                shot.display(),
                if settled { "pagina carregada" } else { "tempo esgotado" }
            );
            b.g.core.flush();
            return if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE };
        }
        if s.dirty {
            b.draw();
        }
        std::thread::sleep(Duration::from_millis(s.wait.unwrap_or(5).clamp(1, 5)));
    }
}

// -------------------------------------------------------------- janela
struct App {
    b: Browser,
    window: Option<Rc<Window>>,
    surface: Option<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    mods: ModifiersState,
    clipboard: Option<arboard::Clipboard>,
    start: Option<Opts>,
}

impl App {
    fn present(&mut self) {
        let (Some(win), Some(surf)) = (&self.window, &mut self.surface) else { return };
        let sz = win.inner_size();
        if sz.width == 0 || sz.height == 0 {
            return;
        }
        self.b.resize(sz.width as i32, sz.height as i32);
        self.b.draw();
        let (w, h) = (self.b.g.w as u32, self.b.g.h as u32);
        if surf.resize(NonZeroU32::new(w).unwrap(), NonZeroU32::new(h).unwrap()).is_err() {
            return;
        }
        let Ok(mut buf) = surf.buffer_mut() else { return };
        let n = buf.len().min(self.b.frame.len());
        buf[..n].copy_from_slice(&self.b.frame[..n]);
        let _ = buf.present();
    }

    fn key(&mut self, ev: &winit::event::KeyEvent) {
        let ctrl = self.mods.control_key();
        let shift = self.mods.shift_key();
        let alt = self.mods.alt_key();
        let send = |b: &mut Browser, k: K| b.key(KeyEv { k, ctrl, shift, alt });
        let named = match &ev.logical_key {
            Key::Named(n) => Some(*n),
            _ => None,
        };
        match named {
            Some(NamedKey::F5) => return self.b.menu(Menu::Reload),
            Some(NamedKey::F6) => return self.b.menu(Menu::FocusAddr),
            Some(NamedKey::BrowserBack) => return self.b.menu(Menu::Back),
            _ => {}
        }
        let k = match named {
            Some(NamedKey::Enter) => Some(K::Enter),
            Some(NamedKey::Backspace) => Some(K::Backspace),
            Some(NamedKey::Delete) => Some(K::Delete),
            Some(NamedKey::Escape) => Some(K::Esc),
            Some(NamedKey::Tab) => Some(K::Tab),
            Some(NamedKey::ArrowLeft) => Some(K::Left),
            Some(NamedKey::ArrowRight) => Some(K::Right),
            Some(NamedKey::ArrowUp) => Some(K::Up),
            Some(NamedKey::ArrowDown) => Some(K::Down),
            Some(NamedKey::Home) => Some(K::Home),
            Some(NamedKey::End) => Some(K::End),
            Some(NamedKey::PageUp) => Some(K::PgUp),
            Some(NamedKey::PageDown) => Some(K::PgDn),
            _ => None,
        };
        if let Some(k) = k {
            return send(&mut self.b, k);
        }
        if ctrl {
            // atalhos pela tecla fisica (o texto com Ctrl vem como controle)
            let c = match ev.physical_key {
                PhysicalKey::Code(code) => keycode_char(code),
                _ => None,
            };
            if c == Some('v') {
                if let Some(t) = self.clipboard.as_mut().and_then(|c| c.get_text().ok()) {
                    self.b.paste(&t);
                }
                return;
            }
            if let Some(c) = c {
                send(&mut self.b, K::Char(c));
            }
            return;
        }
        if let Some(t) = &ev.text {
            for c in t.chars().filter(|c| !c.is_control()) {
                self.b.key(KeyEv { k: K::Char(c), ctrl: false, shift, alt });
            }
        }
    }
}

fn keycode_char(c: KeyCode) -> Option<char> {
    use KeyCode::*;
    let letters = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO, KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV,
        KeyW, KeyX, KeyY, KeyZ,
    ];
    if let Some(i) = letters.iter().position(|&k| k == c) {
        return Some((b'a' + i as u8) as char);
    }
    let digits = [Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9];
    digits.iter().position(|&k| k == c).map(|i| (b'0' + i as u8) as char)
}

impl App {
    /// Encerramento imediato: some com a janela, grava sessao e cookies
    /// (selados) e sai sem esperar o JS das paginas, a rede ou destrutores
    /// longos (liberar um heap de JS grande pode levar segundos).
    fn shutdown(&mut self, el: &ActiveEventLoop) {
        if let Some(w) = &self.window {
            w.set_visible(false);
        }
        self.b.session_save();
        self.b.g.core.flush();
        el.exit();
        std::process::exit(0);
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("Vela")
            .with_inner_size(LogicalSize::new(1200.0, 820.0))
            .with_min_inner_size(LogicalSize::new(480.0, 320.0));
        let win = match el.create_window(attrs) {
            Ok(w) => Rc::new(w),
            Err(e) => {
                message("Vela", &format!("Não foi possível abrir a janela: {e}"));
                el.exit();
                return;
            }
        };
        let ctx = match softbuffer::Context::new(win.clone()) {
            Ok(c) => c,
            Err(e) => {
                message("Vela", &format!("Sem acesso a tela: {e}"));
                el.exit();
                return;
            }
        };
        self.surface = softbuffer::Surface::new(&ctx, win.clone()).ok();
        let PhysicalSize { width, height } = win.inner_size();
        self.b.resize(width as i32, height as i32);
        self.window = Some(win);
        if let Some(o) = self.start.take() {
            match &o.url {
                Some(u) => self.b.tab_new(Some(&vela_engine::url::from_input(u)), false),
                None => {
                    if o.private || !self.b.session_restore() {
                        self.b.tab_new(None, false);
                        self.b.g.editing = false;
                    }
                }
            }
        }
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    fn user_event(&mut self, _el: &ActiveEventLoop, _: ()) {}

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, ev: WindowEvent) {
        match ev {
            WindowEvent::CloseRequested => self.shutdown(el),
            WindowEvent::Resized(sz) => {
                self.b.resize(sz.width as i32, sz.height as i32);
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => self.present(),
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::CursorMoved { position, .. } => self.b.mouse_move(position.x as i32, position.y as i32),
            WindowEvent::CursorLeft { .. } => self.b.mouse_move(-1, -1),
            WindowEvent::MouseInput { state: ElementState::Pressed, button, .. } => {
                let (x, y) = self.cursor();
                match button {
                    MouseButton::Left => self.b.click(x, y, self.mods.control_key()),
                    // meio = Ctrl+clique (aba nova / fechar aba)
                    MouseButton::Middle => self.b.click(x, y, true),
                    MouseButton::Back => self.b.menu(Menu::Back),
                    _ => {}
                }
            }
            WindowEvent::MouseWheel { delta, .. } => match delta {
                MouseScrollDelta::LineDelta(_, y) => self.b.wheel((y * 60.0) as i32),
                MouseScrollDelta::PixelDelta(p) => self.b.wheel(p.y as i32),
            },
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => self.key(&event),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if self.b.quit {
            return self.shutdown(el);
        }
        let s = self.b.step();
        if let Some(w) = &self.window {
            if self.b.g.win_title_dirty {
                w.set_title(&self.b.g.win_title);
            }
            if s.dirty {
                w.request_redraw();
            }
        }
        el.set_control_flow(match s.wait {
            Some(ms) => ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(ms)),
            None => ControlFlow::Wait,
        });
    }
}

impl App {
    fn cursor(&self) -> (i32, i32) {
        self.b.mouse_pos()
    }
}

fn main() -> ExitCode {
    crash_handler();
    let o = parse_args();
    if let Some(l) = &o.log {
        redirect_stdout(l);
    } else if o.console || o.shot.is_some() {
        attach_console();
    }
    // protege contra leitura de memoria por outros programas do usuario
    let measures = vela_platform::harden::harden_process();
    println!("[vela] endurecimento: {}/{} protecoes", measures.iter().filter(|m| m.applied).count(), measures.len());
    let profile = if o.private { None } else { Some(core::profile_dir()) };
    let Some(mut c) = core::Core::init(profile.as_deref()) else {
        message("Vela", "O núcleo do Vela não iniciou (sem entropia do sistema?).");
        return ExitCode::FAILURE;
    };
    if o.private {
        c.status = core::INIT_PRIVATE;
    }
    match c.status {
        core::INIT_FOREIGN_LOCKED => host::notice("Perfil de outro PC/usuário bloqueado: cookies e histórico dele não foram abertos."),
        core::INIT_MEMORY_ONLY => host::notice("Cofre do sistema indisponível: esta sessão fica só em memória."),
        _ => {}
    }
    if !vela_engine::js::AVAILABLE {
        println!("[vela] aviso: compilado sem QuickJS; paginas sem JavaScript");
    }
    let core = Rc::new(c);
    net::set_client(core.client.clone());
    // sobe o pool de rede agora para proteger as threads dele tambem
    net::spawn(false, None, || (), |_| ());
    net::drain(200);
    vela_platform::harden::protect_new_threads();

    let b = Browser::new(core.clone(), 1200, 820, o.private);
    if o.shot.is_some() {
        return capture(b, &o);
    }
    let el = match EventLoop::new() {
        Ok(e) => e,
        Err(e) => {
            message("Vela", &format!("Sem sistema de janelas: {e}"));
            return ExitCode::FAILURE;
        }
    };
    let proxy = Mutex::new(el.create_proxy());
    net::set_waker(Box::new(move || {
        if let Ok(p) = proxy.lock() {
            let _ = p.send_event(());
        }
    }));
    let mut app =
        App { b, window: None, surface: None, mods: ModifiersState::empty(), clipboard: arboard::Clipboard::new().ok(), start: Some(o) };
    let r = el.run_app(&mut app);
    app.b.g.core.flush();
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            message("Vela", &format!("{e}"));
            ExitCode::FAILURE
        }
    }
}
