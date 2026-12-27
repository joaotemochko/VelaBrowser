//! Motor de paginas do Vela, todo em Rust (o unico C restante e o QuickJS,
//! atras de bindings em `js`).
//!
//! Fluxo de uma pagina: `dom::parse_html` -> `css::style_doc` ->
//! `layout::layout_doc` (gera a display list) -> `paint::paint`.
//! Tudo que mexe no DOM roda na thread principal; downloads e decodificacao
//! vao para o pool de `net`.

// Porte de codigo C cheio de indices paralelos: trocar por iteradores
// so trocaria a forma, com risco de mudar o comportamento.
#![allow(clippy::needless_range_loop)]

pub mod css;
pub mod dom;
pub mod gfx;
pub mod js;
pub mod layout;
pub mod net;
pub mod paint;
pub mod text;
pub mod url;
pub mod util;
