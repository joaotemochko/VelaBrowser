#!/usr/bin/env bash
# Compila o navegador Vela para Linux: dist/linux-x64/vela
#
# Gera em dist/linux-x64/:
#   vela              O NAVEGADOR, todo em Rust (o unico C e o QuickJS)
#   vela-tool         ferramenta de desenvolvimento (sites, Shield, auditoria)
#   vela_core.h       API C do nucleo (para o Pulsar OS)
# e, com --pulsar, dist/pulsar/libvela_core.a (sem std, para o Pulsar OS).
#
# Precisa de: Rust, gcc (compila o QuickJS), curl e fontes (Noto/DejaVu).
#   Debian/Ubuntu: sudo apt install build-essential curl fonts-noto-core
#   Fedora:        sudo dnf install gcc curl google-noto-sans-fonts
# A janela usa X11 ou Wayland, carregados em tempo de execucao.
#
# Uso:
#   scripts/build.sh                  # vela + testes
#   scripts/build.sh --run            # compila e abre o navegador
#   scripts/build.sh --all            # tudo: testes, lint, paginas, Pulsar, sites, seguranca
#   scripts/build.sh --debug --no-test
#   scripts/build.sh --install-rust   # instala o rustup se faltar
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

PROFILE=release; TEST=1; LINT=0; PAGES=0; PULSAR=0; SITES=0; SECURITY=0; INSTALL=0; RUN=0
for a in "$@"; do
    case "$a" in
        --debug) PROFILE=debug ;;
        --no-test) TEST=0 ;;
        --lint) LINT=1 ;;
        --pages) PAGES=1 ;;
        --pulsar) PULSAR=1 ;;
        --sites) SITES=1 ;;
        --security) SECURITY=1 ;;
        --all) LINT=1; PAGES=1; PULSAR=1; SITES=1; SECURITY=1 ;;
        --install-rust) INSTALL=1 ;;
        --run) RUN=1 ;;
        -h|--help) sed -n '2,21p' "$0"; exit 0 ;;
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
for t in cc curl; do
    if ! command -v "$t" >/dev/null; then
        echo "Falta '$t'. Debian/Ubuntu: sudo apt install build-essential curl   (Fedora: sudo dnf install gcc curl)" >&2
        exit 1
    fi
done
rustc --version

CARGO_PROFILE=(); [ "$PROFILE" = release ] && CARGO_PROFILE=(--release)

if [ "$LINT" = 1 ]; then
    step "Formatacao e lint"
    cargo fmt --all --check
    cargo clippy --workspace --all-targets -- -D warnings
fi

DIST="$ROOT/dist/linux-x64"
mkdir -p "$DIST"

# ---------------------------------------------------- o navegador (vela)
step "QuickJS (download conferido por SHA-256)"
"$ROOT/scripts/fetch-deps.sh"

# o binario distribuido nao pode levar caminhos deste PC (nome do usuario)
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="--remap-path-prefix=$HOME/.cargo=cargo --remap-path-prefix=$ROOT=vela"
step "Navegador e vela-tool ($PROFILE)"
cargo build -p vela -p vela-tool "${CARGO_PROFILE[@]}"
cp "target/$PROFILE/vela" "target/$PROFILE/vela-tool" crates/vela-ffi/include/vela_core.h "$DIST/"
strip "$DIST/vela" "$DIST/vela-tool" 2>/dev/null || true

if [ "$TEST" = 1 ]; then
    step "Testes"
    cargo test --workspace
    step "Teste do navegador: pagina inicial desenhada (sem janela)"
    "$DIST/vela" --privado --captura "$DIST/teste-inicio.png" --espera 3000
    [ -s "$DIST/teste-inicio.png" ] || { echo "o vela nao desenhou a pagina inicial" >&2; exit 1; }
    echo "  ok: $DIST/teste-inicio.png"
fi

if [ "$PAGES" = 1 ]; then
    step "Paginas de teste (tests/pages): JavaScript 53/53"
    (cd tests/pages && exec python3 -m http.server 8765 --bind 127.0.0.1 >/dev/null 2>&1) &
    SRV=$!
    trap 'kill $SRV 2>/dev/null || true' EXIT
    sleep 1
    "$DIST/vela" --privado http://127.0.0.1:8765/js.html --log "$DIST/teste-js.log" --captura "$DIST/teste-js.png" --espera 15000
    RES="$(grep -o 'RESUMO [0-9]*/[0-9]*' "$DIST/teste-js.log" | tail -1)"
    echo "  $RES"
    [ -n "$RES" ] && [ "$(echo "$RES" | awk -F'[ /]' '{print ($2==$3)}')" = 1 ] || { echo "js.html: ${RES:-nao terminou}" >&2; exit 1; }
    for pg in grid css; do "$DIST/vela" --privado "http://127.0.0.1:8765/$pg.html" --captura "$DIST/teste-$pg.png" --espera 8000; done
    kill $SRV 2>/dev/null || true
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
