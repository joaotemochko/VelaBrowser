//! Pilha grande na thread principal: o QuickJS e o layout recursivo precisam
//! de mais que o 1 MiB padrao do Windows.
fn main() {
    let target = std::env::var("TARGET").unwrap_or_default();
    const STACK: u32 = 32 << 20;
    if target.contains("windows") {
        if target.contains("msvc") {
            println!("cargo:rustc-link-arg-bins=/STACK:{STACK}");
            // sem console (o --console anexa um)
            println!("cargo:rustc-link-arg-bins=/SUBSYSTEM:WINDOWS");
            println!("cargo:rustc-link-arg-bins=/ENTRY:mainCRTStartup");
        } else {
            println!("cargo:rustc-link-arg-bins=-Wl,--stack,{STACK}");
            println!("cargo:rustc-link-arg-bins=-mwindows");
        }
    }
}
