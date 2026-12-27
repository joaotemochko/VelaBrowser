# Roteiro: migração C → Rust

A migração foi incremental até o porte completo do motor (dezembro de 2026):
no Linux e no Windows o navegador agora é todo em Rust, e o único C é o
QuickJS. O motor C (`legacy/engine-c`) continua sendo o do Pulsar OS até o
navegador Rust rodar lá (ver "`std` no Pulsar").

## Fase 0: concluída

- [x] Repositório organizado (workspace Rust, `legacy/engine-c` por subsistema, CI)
- [x] `vela-platform`: relógio, entropia, cofre de chaves (Pulsar / Linux / Windows-DPAPI)
- [x] `vela-cookies`: RFC 6265bis, cifrado, particionado; ligado ao `net.c` e ao `js.c`
- [x] `vela-shield`: filtros EasyList/hosts, lista embutida, limpeza de URL; ligado ao `net.c` e ao `main.c`
- [x] `vela-tabs`: política de congelamento, descarte e restauração
- [x] Núcleo compila sem `std` para o Pulsar
- [x] `vela-net`: HTTP/1.1 + TLS 1.3 (rustls), keep-alive, 6 conexões por host, Happy Eyeballs (Linux/Windows)
- [x] Cookies contra backdoors: sessões fora do disco, TPM + DPAPI, memória `NOACCESS`, processo endurecido
- [x] Scripts de build (`scripts/build.ps1`, `scripts/build.sh`) e teste com sites reais (`vela-tool sites`)
- [x] Navegador `vela.exe`/`vela` (motor C sobre SDL2), abas, sessão, histórico cifrado
- [x] Compatibilidade: CSS Grid completo, `aspect-ratio`, `object-fit`, alturas %, `Intl`,
      `CSSStyleSheet`/`adoptedStyleSheets`, `Worker` emulado, módulos `data:`, eventos `load` de `<img>`,
      limites de desktop (URL 8 KB, 1024 scripts, heap JS de 1 GB), correção de crash no QuickJS
- [x] **Motor portado para Rust** (`crates/vela-engine`): DOM e parser HTML, CSS (cascata,
      seletores, valores, `@media`/`@supports`/`@font-face`), layout (bloco, inline, floats,
      flex, grid, tabelas, posicionamento), pintura, gradientes, fontes (`ab_glyph`, WOFF/WOFF2),
      imagens (`image`), SVG (`resvg`), pool de rede; JS pelo QuickJS via FFI
- [x] **Navegador em Rust** (`apps/vela`): janela winit + softbuffer, abas, sessão e histórico
      cifrados, formulários, modo captura sem janela; usa o `vela-net` (TLS 1.3) no lugar do
      `net.c`/BearSSL. Mesmas capturas do motor C nos sites testados e 53/53 no `js.html`

## Fase 1: abas e rede segura

1. ~~Abas no motor C~~ (feito): estado por aba, barra de abas, atalhos, sessão
   restaurada, descarte por memória pelo `vela-tabs`. Próximo: carga em
   segundo plano completa (hoje só o HTML chega com a aba atrás) e timers
   limitados a 1/s em vez de pausados.
2. ~~`vela-net` no motor~~ (feito no navegador Rust). Próximo: HTTP/2 e levar
   o `vela-net` ao Pulsar (rustls com um provedor de criptografia `no_std`).
3. **Broker de chaves no Windows** (como a *App-Bound Encryption* do Chrome):
   um serviço que só entrega a chave ao executável assinado do Vela. TPM no Linux.
4. **HSTS** (com lista de pré-carga) e bloqueio de conteúdo misto.
5. Painel do Shield na UI: contador por aba, "pausar neste site", listas
   EasyList/EasyPrivacy baixadas e atualizadas (`vela_shield_add_list`).
6. Cofre de chaves no kernel do Pulsar ([PULSAR.md](PULSAR.md)) para ter
   cookies persistentes no Pulsar.

## Fase 2: parsers seguros

Os parsers eram a maior superfície de ataque (S10 da análise). Com o porte:

| Módulo C | Hoje em Rust | Observação |
|---|---|---|
| `image.c` (stb_image, nanosvg) | `image` (PNG, JPEG, GIF, WebP, BMP, ICO) + `resvg` | feito; decodificação nos workers, com limite de tamanho |
| `woff.c`, `varfont.c`, `font.c` (stb_truetype) | `ab_glyph` + `woff.rs` (WOFF/WOFF2 com `brotli-decompressor`) | feito |
| `dom.c` (parser HTML) | `vela-engine::dom` (porte próprio) | trocar por `html5ever` para conformidade WHATWG total |
| `css.c` | `vela-engine::css` (porte próprio) | avaliar `cssparser` + `selectors` (Servo) |
| `layout.c`, `grid.c` | `vela-engine::layout` (porte próprio) | avaliar `taffy` para flex/grid |
| `js.c` + QuickJS | bindings em `vela-engine::js` + QuickJS (C) | único C restante; ver Fase 3 |

**DBSC** (sessões presas ao dispositivo, ver [SEGURANCA.md](SEGURANCA.md)) entra
nesta fase, com o TPM no Linux/Windows e o cofre do kernel no Pulsar.

## Fase 3: isolamento

- Processo de rede/cookies separado do processo de conteúdo (JS + parsers). O
  conteúdo pede cookies por IPC e nunca segura a chave.
- No Pulsar: pedir ao kernel um mecanismo de sandbox (sem sockets nem arquivos
  para o processo de conteúdo).
- JS: manter o QuickJS via FFI (`rquickjs`) dentro do processo isolado, ou
  avaliar o Boa (JS em Rust puro).

## `std` no Pulsar

Muitos crates do ecossistema (html5ever, rustls com `std`, resvg) assumem
`std`. Há duas saídas:

1. manter `no_std` + `alloc` só onde for viável (o núcleo já está assim);
2. **portar a `std` do Rust para o Pulsar** (um alvo `x86_64-unknown-pulsar`,
   como o Redox OS fez), apoiado na libc do userspace.

A segunda é a recomendada a médio prazo. Ela destrava o ecossistema inteiro e
continua compatível com o código atual.
