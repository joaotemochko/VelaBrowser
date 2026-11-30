#!/usr/bin/env bash
# Compila o navegador Vela para Linux: dist/linux-x64/vela
#
# Gera em dist/linux-x64/:
#   vela              O NAVEGADOR (motor + nucleo Rust + janela)
#   vela-tool         ferramenta de desenvolvimento (sites, Shield, auditoria)
#   vela_core.h       API C do nucleo
# e, com --pulsar, dist/pulsar/libvela_core.a (sem std, para o Pulsar OS).
#
# Precisa de: Rust, gcc, make, libsdl2-dev e curl.
#   Debian/Ubuntu: sudo apt install build-essential libsdl2-dev curl fonts-noto-core
#   Fedora:        sudo dnf install gcc make SDL2-devel curl google-noto-sans-fonts
#
# Uso:
#   scripts/build.sh                  # vela + testes
#   scripts/build.sh --run            # compila e abre o navegador
#   scripts/build.sh --all            # tudo: testes, lint, Pulsar, sites, seguranca
#   scripts/build.sh --debug --no-test
#   scripts/build.sh --install-rust   # instala o rustup se faltar
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

PROFILE=release; TEST=1; LINT=0; PULSAR=0; SITES=0; SECURITY=0; INSTALL=0; RUN=0
for a in "$@"; do
    case "$a" in
        --debug) PROFILE=debug ;;
        --no-test) TEST=0 ;;
        --lint) LINT=1 ;;
        --pulsar) PULSAR=1 ;;
        --sites) SITES=1 ;;
        --security) SECURITY=1 ;;
        --all) LINT=1; PULSAR=1; SITES=1; SECURITY=1 ;;
        --install-rust) INSTALL=1 ;;
        --run) RUN=1 ;;
        -h|--help) sed -n '2,20p' "$0"; exit 0 ;;
        *) echo "opcao desconhecida: $a" >&2; exit 2 ;;
    esac
done

step() { printf '\n\033[36m==> %s\033[0m\n' "$*"; }

# ------------------------------------------------------------- toolchain
[ -d "$HOME/.cargo/bin" ] && export PATH="$HOME/.cargo/bin:$PATH"
if ! command -v cargo >/dev/null; then
    if [ "$INSTALL" = 1 ]; then
        step "Instalando o rustup"
        curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
        export PATH="$HOME/.cargo/bin:$PATH"
    else
        echo "Rust nao encontrado. Rode com --install-rust ou veja https://rustup.rs" >&2
        exit 1
    fi
fi
for t in cc make curl sdl2-config; do
    if ! command -v "$t" >/dev/null; then
        echo "Falta '$t'. Debian/Ubuntu: sudo apt install build-essential libsdl2-dev curl   (Fedora: sudo dnf install gcc make SDL2-devel curl)" >&2
        exit 1
    fi
done
rustc --version

CARGO_PROFILE=(); [ "$PROFILE" = release ] && CARGO_PROFILE=(--release)

# ----------------------------------------------------------------- build
if [ "$LINT" = 1 ]; then
    step "Formatacao e lint"
    cargo fmt --all --check
    cargo clippy --workspace --all-targets -- -D warnings
fi

DIST="$ROOT/dist/linux-x64"
mkdir -p "$DIST"

# ---------------------------------------------------- o navegador (vela)
step "Dependencias do motor (download conferido por SHA-256)"
"$ROOT/scripts/fetch-deps.sh"

# o binario distribuido nao pode levar caminhos deste PC (nome do usuario)
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="--remap-path-prefix=$HOME/.cargo=cargo --remap-path-prefix=$ROOT=vela"
step "Nucleo Rust para o motor"
cargo build -p vela-ffi --release

step "Motor + janela -> vela"
make -C legacy/engine-c -f Makefile.host -j"$(nproc)"
cp legacy/engine-c/build-host/vela "$DIST/"
strip "$DIST/vela" 2>/dev/null || true

# ---------------------------------------------------- ferramenta e testes
step "vela-tool e testes ($PROFILE)"
cargo build --workspace "${CARGO_PROFILE[@]}"
if [ "$TEST" = 1 ]; then cargo test --workspace; fi
cp "target/$PROFILE/vela-tool" crates/vela-ffi/include/vela_core.h "$DIST/"

if [ "$TEST" = 1 ]; then
    step "Teste do navegador: abre a pagina inicial e salva a tela"
    # sem monitor (CI/servidor): driver de video "dummy" do SDL
    if [ -z "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then export SDL_VIDEODRIVER=dummy; fi
    "$DIST/vela" --privado --captura "$DIST/teste-inicio.bmp" --espera 5000
    [ -s "$DIST/teste-inicio.bmp" ] || { echo "o vela nao abriu corretamente" >&2; exit 1; }
    echo "  janela abriu e desenhou: $DIST/teste-inicio.bmp"
fi

if [ "$PULSAR" = 1 ]; then
    step "Nucleo sem std para o Pulsar OS (x86_64-unknown-none)"
    rustup target add x86_64-unknown-none
    cargo pulsar
    mkdir -p "$ROOT/dist/pulsar"
    cp target/x86_64-unknown-none/release/libvela_core.a crates/vela-ffi/include/vela_core.h "$ROOT/dist/pulsar/"
fi

if [ "$SECURITY" = 1 ]; then
    step "Auditoria: backdoor do mesmo usuario tentando ler a memoria"
    "$DIST/vela-tool" security
fi
if [ "$SITES" = 1 ]; then
    step "Sites reais (Shield + cookies + TLS)"
    "$DIST/vela-tool" sites
fi

step "Pronto: $DIST"
ls -la "$DIST"
if [ "$RUN" = 1 ]; then exec "$DIST/vela"; fi
