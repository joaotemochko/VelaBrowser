//! Compila o QuickJS (o unico C do motor) e o shim dos bindings.
//!
//! Procura as fontes em VELA_QUICKJS_DIR, ou em third_party/quickjs na raiz
//! do repositorio (baixadas por scripts/fetch-deps). Sem as fontes, ou com
//! um compilador que nao entende o C do QuickJS (MSVC), o motor compila
//! sem JavaScript (`cfg(vela_nojs)`).

use std::path::PathBuf;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(vela_nojs)");
    println!("cargo:rerun-if-env-changed=VELA_QUICKJS_DIR");
    println!("cargo:rerun-if-env-changed=VELA_NO_QUICKJS");
    println!("cargo:rerun-if-changed=src/js/qjs_shim.c");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest.join("../..");
    let dir = std::env::var_os("VELA_QUICKJS_DIR")
        .map(PathBuf::from)
        .into_iter()
        .chain([root.join("third_party/quickjs"), root.join("legacy/engine-c/third_party/quickjs")])
        .find(|d| d.join("quickjs.c").is_file());
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let Some(dir) = dir else {
        println!("cargo:warning=QuickJS nao encontrado (rode scripts/fetch-deps): motor sem JavaScript");
        println!("cargo:rustc-cfg=vela_nojs");
        return;
    };
    if std::env::var_os("VELA_NO_QUICKJS").is_some_and(|v| v == "1") {
        println!("cargo:warning=VELA_NO_QUICKJS=1: motor sem JavaScript");
        println!("cargo:rustc-cfg=vela_nojs");
        return;
    }
    if target_env == "msvc" {
        println!("cargo:warning=QuickJS precisa de GCC/Clang (alvo *-windows-gnu no Windows): motor sem JavaScript");
        println!("cargo:rustc-cfg=vela_nojs");
        return;
    }
    let version = std::fs::read_to_string(dir.join("VERSION")).unwrap_or_else(|_| "?".into());
    let mut b = cc::Build::new();
    b.include(&dir)
        .define("_GNU_SOURCE", None)
        .define("CONFIG_VERSION", Some(format!("\"{}\"", version.trim()).as_str()))
        .flag_if_supported("-std=gnu11")
        .flag_if_supported("-fno-strict-aliasing")
        .warnings(false)
        .opt_level(2);
    // o binario nao leva caminhos deste PC
    b.flag_if_supported(format!("-ffile-prefix-map={}=quickjs", dir.display()).as_str());
    for f in ["quickjs.c", "libregexp.c", "libunicode.c", "cutils.c", "dtoa.c"] {
        b.file(dir.join(f));
        println!("cargo:rerun-if-changed={}", dir.join(f).display());
    }
    b.file(manifest.join("src/js/qjs_shim.c"));
    b.compile("quickjs");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if os == "windows" || os == "linux" {
        println!("cargo:rustc-link-lib=pthread");
    }
    if os == "linux" {
        println!("cargo:rustc-link-lib=m");
    }
}
