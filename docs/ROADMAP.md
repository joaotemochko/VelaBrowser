# Roteiro: migração C → Rust

A migração é incremental. Cada passo deixa o Vela funcionando no Pulsar, e o
motor C encolhe à medida que os módulos passam para `crates/`, ligados pela
`libvela_core.a`.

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

## Fase 1: abas e rede segura

1. **`struct Page` no motor C**: tirar `doc`, `shown`, `hist`, `scroll_y` e
   a fila de scripts dos globais, passar o `Page*` adiante e ligar o
   `vela-tabs` (barra de abas, `js_tick` respeitando `timer_budget`, só a aba
   ativa faz `relayout`/`paint`).
2. **`vela-net` no motor**: ligar o `vela-net` (já pronto no Linux/Windows) ao
   motor no lugar do `net.c`/BearSSL, adicionar HTTP/2 e levá-lo ao Pulsar
   (rustls com um provedor de criptografia `no_std`).
3. **Broker de chaves no Windows** (como a *App-Bound Encryption* do Chrome):
   um serviço que só entrega a chave ao executável assinado do Vela. TPM no Linux.
4. **HSTS** (com lista de pré-carga) e bloqueio de conteúdo misto.
5. Painel do Shield na UI: contador por aba, "pausar neste site", listas
   EasyList/EasyPrivacy baixadas e atualizadas (`vela_shield_add_list`).
6. Cofre de chaves no kernel do Pulsar ([PULSAR.md](PULSAR.md)) para ter
   cookies persistentes no Pulsar.

## Fase 2: parsers seguros

Os parsers são a maior superfície de ataque (S10 da análise). Vão nesta ordem:

| Módulo C | Substituto em Rust | Observação |
|---|---|---|
| `image.c` (stb_image, nanosvg) | `png`, `zune-jpeg`, `gif`, `resvg` | maior histórico de CVEs; prioridade |
| `woff.c`, `varfont.c`, `font.c` (stb_truetype) | `skrifa` + `swash` (ou `fontdue`) | fontes web são entrada hostil |
| `dom.c` (parser HTML) | `html5ever` | parser conforme a especificação WHATWG |
| `css.c` | `cssparser` + `selectors` (Servo) | a cascata pode ser portada aos poucos |
| `layout.c` | `taffy` (flex/grid/block) + texto próprio | |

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
