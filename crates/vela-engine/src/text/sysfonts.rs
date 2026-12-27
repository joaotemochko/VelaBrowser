//! As 19 fontes "embutidas" do motor vem das fontes do sistema (porte de
//! host_fonts.c). Ordem:
//!   0-3  sans R/B/I/BI     4-5 mono R/B     6 simbolos
//!   7-10 serif R/B/I/BI    11-14 metricas de Arial   15-18 metricas de Times
//! Cada posicao tem candidatos; o primeiro que existir vence. Faltando um,
//! usa a sans regular (o texto aparece, so sem o estilo).

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

#[cfg(windows)]
const CAND: [&[&str]; 19] = [
    &["segoeui.ttf", "arial.ttf"],
    &["segoeuib.ttf", "arialbd.ttf"],
    &["segoeuii.ttf", "ariali.ttf"],
    &["segoeuiz.ttf", "arialbi.ttf"],
    &["consola.ttf", "cour.ttf"],
    &["consolab.ttf", "courbd.ttf"],
    &["seguisym.ttf", "segmdl2.ttf"],
    &["georgia.ttf", "times.ttf"],
    &["georgiab.ttf", "timesbd.ttf"],
    &["georgiai.ttf", "timesi.ttf"],
    &["georgiaz.ttf", "timesbi.ttf"],
    &["arial.ttf"],
    &["arialbd.ttf"],
    &["ariali.ttf"],
    &["arialbi.ttf"],
    &["times.ttf"],
    &["timesbd.ttf"],
    &["timesi.ttf"],
    &["timesbi.ttf"],
];

#[cfg(not(windows))]
const CAND: [&[&str]; 19] = [
    &["NotoSans-Regular.ttf", "DejaVuSans.ttf", "LiberationSans-Regular.ttf"],
    &["NotoSans-Bold.ttf", "DejaVuSans-Bold.ttf", "LiberationSans-Bold.ttf"],
    &["NotoSans-Italic.ttf", "DejaVuSans-Oblique.ttf", "LiberationSans-Italic.ttf"],
    &["NotoSans-BoldItalic.ttf", "DejaVuSans-BoldOblique.ttf", "LiberationSans-BoldItalic.ttf"],
    &["NotoSansMono-Regular.ttf", "DejaVuSansMono.ttf", "LiberationMono-Regular.ttf"],
    &["NotoSansMono-Bold.ttf", "DejaVuSansMono-Bold.ttf", "LiberationMono-Bold.ttf"],
    &["DejaVuSans.ttf", "NotoSansSymbols-Regular.ttf", "NotoSansSymbols2-Regular.ttf"],
    &["NotoSerif-Regular.ttf", "DejaVuSerif.ttf", "LiberationSerif-Regular.ttf"],
    &["NotoSerif-Bold.ttf", "DejaVuSerif-Bold.ttf", "LiberationSerif-Bold.ttf"],
    &["NotoSerif-Italic.ttf", "DejaVuSerif-Italic.ttf", "LiberationSerif-Italic.ttf"],
    &["NotoSerif-BoldItalic.ttf", "DejaVuSerif-BoldItalic.ttf", "LiberationSerif-BoldItalic.ttf"],
    &["LiberationSans-Regular.ttf", "Arimo-Regular.ttf", "NotoSans-Regular.ttf", "DejaVuSans.ttf"],
    &["LiberationSans-Bold.ttf", "Arimo-Bold.ttf", "NotoSans-Bold.ttf", "DejaVuSans-Bold.ttf"],
    &["LiberationSans-Italic.ttf", "Arimo-Italic.ttf", "NotoSans-Italic.ttf", "DejaVuSans-Oblique.ttf"],
    &["LiberationSans-BoldItalic.ttf", "Arimo-BoldItalic.ttf", "NotoSans-BoldItalic.ttf", "DejaVuSans-BoldOblique.ttf"],
    &["LiberationSerif-Regular.ttf", "Tinos-Regular.ttf", "NotoSerif-Regular.ttf", "DejaVuSerif.ttf"],
    &["LiberationSerif-Bold.ttf", "Tinos-Bold.ttf", "NotoSerif-Bold.ttf", "DejaVuSerif-Bold.ttf"],
    &["LiberationSerif-Italic.ttf", "Tinos-Italic.ttf", "NotoSerif-Italic.ttf", "DejaVuSerif-Italic.ttf"],
    &["LiberationSerif-BoldItalic.ttf", "Tinos-BoldItalic.ttf", "NotoSerif-BoldItalic.ttf", "DejaVuSerif-BoldItalic.ttf"],
];

#[cfg(windows)]
fn font_path(name: &str) -> Option<PathBuf> {
    let win = std::env::var_os("WINDIR").or_else(|| std::env::var_os("SystemRoot")).unwrap_or_else(|| "C:\\Windows".into());
    let p = Path::new(&win).join("Fonts").join(name);
    if p.is_file() {
        return Some(p);
    }
    // fontes instaladas so para o usuario
    let la = std::env::var_os("LOCALAPPDATA")?;
    let p = Path::new(&la).join("Microsoft\\Windows\\Fonts").join(name);
    p.is_file().then_some(p)
}

#[cfg(not(windows))]
fn find_in(dir: &Path, name: &str, depth: u32) -> Option<PathBuf> {
    let rd = std::fs::read_dir(dir).ok()?;
    let mut subdirs = Vec::new();
    for e in rd.flatten() {
        let fname = e.file_name();
        let s = fname.to_string_lossy();
        if s.starts_with('.') {
            continue;
        }
        let p = e.path();
        if s == name {
            return Some(p);
        }
        if depth > 0 && p.is_dir() {
            subdirs.push(p);
        }
    }
    subdirs.iter().find_map(|d| find_in(d, name, depth - 1))
}

#[cfg(not(windows))]
fn font_path(name: &str) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(|h| Path::new(&h).join(".local/share/fonts"));
    let mut roots = vec![PathBuf::from("/usr/share/fonts"), PathBuf::from("/usr/local/share/fonts")];
    roots.extend(home);
    roots.iter().find_map(|r| find_in(r, name, 4))
}

static CACHE: [OnceLock<Option<Arc<[u8]>>>; 19] = [const { OnceLock::new() }; 19];

/// Bytes da fonte da posicao `slot` (None se o sistema nao tem nenhuma).
pub fn load(slot: usize) -> Option<Arc<[u8]>> {
    if slot >= 19 {
        return None;
    }
    CACHE[slot]
        .get_or_init(|| {
            let found = CAND[slot].iter().find_map(|n| font_path(n).and_then(|p| std::fs::read(p).ok()));
            match found {
                Some(b) => Some(b.into()),
                None if slot != 0 => load(0),
                None => None,
            }
        })
        .clone()
}
