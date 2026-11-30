# Análise do Vela (motor C, commit `c7535df`)

Esta análise cobre as cerca de 18 mil linhas de C do motor original e o que mudou nesta reorganização.

## O que já está bom

- **Escopo impressionante para o tamanho.** Há parser HTML tolerante, cascata CSS
  completa (`:is/:where`, `@layer`, `oklch`, `color-mix`), flex, grid, tabelas,
  floats, fontes variáveis, WOFF2, QuickJS com módulos ES e import maps.
- **Desempenho pensado desde o início.** A rede é não bloqueante (8 conexões,
  keep-alive, retomada de sessão TLS), o estilo é calculado em paralelo por
  subárvores, folhas e imagens são decodificadas em workers e a primeira
  pintura acontece antes dos scripts.
- **Superfície pequena de SO.** O motor usa cerca de 25 chamadas `sys_*` e
  `app_*`. Isso torna o porte para Linux e Windows bem viável: basta uma camada
  de plataforma.

## Problemas encontrados

### Segurança: críticos (os de cookies já foram corrigidos)

| # | Problema | Onde (original) | Impacto | Status |
|---|---|---|---|---|
| S1 | `document.cookie` devolvia **todos** os cookies, inclusive `HttpOnly` | `js.c` `n_cookie` → `cookies_get` | Qualquer XSS rouba o cookie de sessão. É exatamente o roubo que o projeto quer evitar | **corrigido** |
| S2 | O atributo `Secure` era ignorado: cookies de HTTPS também iam em HTTP | `net.c` `cookies_set/get` | Quem escuta a rede (Wi-Fi público) captura a sessão | **corrigido** |
| S3 | `Domain=` aceitava sufixos públicos (`Domain=com.br`) | `net.c` `cookies_set` | *Cookie tossing*: um site planta cookies em todos os `.com.br` | **corrigido** |
| S4 | O caminho casava por prefixo puro (`/admin` casava `/administrator`) | `net.c` `cookies_get` (`strncmp`) | Cookies vazam para caminhos vizinhos | **corrigido** |
| S5 | Sem `SameSite`: todo cookie ia em pedidos de outros sites | `net.c` | CSRF | **corrigido** (padrão `Lax`) |
| S6 | `Expires` era ignorado; só `Max-Age<=0` apagava | `net.c` `cookies_set` | Cookies "de 1 hora" viviam a sessão toda | **corrigido** |
| S7 | Cookies de terceiros eram compartilhados entre sites | `net.c` | Rastreamento entre sites | **corrigido** (particionados) |
| S8 | Valores em claro no heap; o buffer do pedido HTTP era reaproveitado sem apagar | `net.c` | Dumps de memória e leituras fora do limite expõem sessões | **corrigido** (cifrados, buffers zerados) |
| S9 | TLS até 1.2 (BearSSL), sem HSTS, sem OCSP/CT | `tls.c` | Sites que exigem 1.3 falham; sem HSTS, o primeiro acesso por `http://` permite *SSL stripping* | pendente (rustls, ver roteiro) |
| S10 | Tudo num processo só: parsers C (HTML, CSS, PNG/JPEG/GIF via stb_image, WOFF2, TrueType) e JS no mesmo espaço de endereços dos cookies e do TLS | todo o motor | Um único estouro de buffer num decodificador de imagem dá acesso a tudo | pendente (Rust + isolamento) |

O S10 é o motivo principal da troca de linguagem: um navegador passa o dia
interpretando bytes escritos por desconhecidos. O C deixa cada parser como uma
porta de entrada possível, e os decodificadores `stb_*` têm um longo histórico de CVEs.

### Arquitetura

- **Estado global único.** `doc`, `shown`, `hist`, `scroll_y` e a fila de
  scripts são globais em `main.c`, e o motor assume uma página só. **Não existe
  como ter abas** sem antes colocar esse estado numa estrutura `Page`. O
  `vela-tabs` já está pronto para quando isso acontecer.
- **Acoplado ao Pulsar.** Há chamadas `sys_*` espalhadas por 6 arquivos e a
  interface (`app_*`, `Fb`, `WmEvent`) está misturada com a lógica de navegação em `main.c`.
- **O repositório não compilava sozinho.** Faltavam `pulsar.h`, BearSSL,
  QuickJS, stb e nanosvg, e não havia Makefile nem descrição das dependências.
- **Sem testes.** Nenhum teste automatizado em 18 mil linhas.
- **Código muito denso.** Funções inteiras em uma linha e `css.c` com 2.847
  linhas e 154 KB. Isso dificulta revisão e porte.
- **Pasta raiz bagunçada.** Código, cabeçalho, script de linker, JS embutido
  e `certs.c` gerado (360 KB) misturados no mesmo nível.

## Por que Rust

| Requisito | C | C++ | Zig | **Rust** |
|---|---|---|---|---|
| Segurança de memória ao ler HTML/CSS/imagens hostis | não | parcial | parcial | **sim (verificada pelo compilador)** |
| Rodar num kernel novo sem libc completa | sim | difícil | sim | **sim (`no_std` + `alloc`)** |
| Linux e Windows nativos | sim | sim | sim | **sim** |
| Ecossistema de navegador | pouco | Chromium/Gecko (enormes) | pouco | **Servo: html5ever, cssparser, selectors; taffy (flex/grid), rustls (TLS 1.3), skrifa/swash (fontes), resvg** |
| Concorrência sem condições de corrida | manual | manual | manual | **verificada (`Send`/`Sync`)** |

O próprio Firefox migra partes críticas para Rust (Stylo, WebRender) pelo
mesmo motivo. Como o porte é incremental via FFI, o Vela continua
funcionando durante toda a migração.

## O que foi feito nesta reorganização

1. **Repositório organizado.** O workspace Rust fica em `crates/` e `apps/`, e o
   motor C em `legacy/engine-c/`, separado por subsistema (`git mv`, histórico
   preservado). Foram adicionados Makefile, descrição das dependências,
   `.gitignore` e CI para Linux, Windows e Pulsar.
2. **Núcleo de privacidade em Rust**, ligado ao motor C por `libvela_core.a`:
   - `vela-cookies`: RFC 6265bis completa, valores cifrados e particionamento
     (corrige S1 a S8);
   - `vela-shield`: bloqueio no `job_start` do `net.c`, inclusive em
     redirecionamentos, e limpeza de URL ao navegar;
   - `vela-vault` + `vela-platform`: chave mestra com DPAPI no Windows,
     arquivo `0600` no Linux e efêmera no Pulsar (proposta de syscall em
     [PULSAR.md](PULSAR.md)).
3. **`vela-tabs`**: política de abas pronta e testada.
4. **Verificado:** 45 testes passam no Windows, clippy está limpo e o núcleo
   compila sem `std` para `x86_64-unknown-none`. As partes alteradas do C
   (`net.c` e as linhas novas de `main.c`) passam numa checagem de sintaxe
   e tipos com um `pulsar.h` de mentira (stub). O binário completo para o Pulsar
   **não foi compilado aqui**, porque o SDK do Pulsar e as bibliotecas de
   terceiros não estão no repositório.
