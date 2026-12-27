# Arquitetura

## Camadas

```
┌──────────────────────────── navegador ──────────────────────────────────┐
│  janela, abas, barra, sessão, histórico      apps/vela (winit+softbuffer)│
├──────────────────────────── motor (Rust) ───────────────────────────────┤
│  DOM · CSS · layout (+grid) · pintura · fontes · imagens/SVG · pool de rede │
│  crates/vela-engine            JS: QuickJS (o único C) via FFI          │
├──────────────────────────── rede ───────────────────────────────────────┤
│  vela-net: HTTP/1.1 + TLS 1.3 (rustls), Shield e cookies em todo pedido  │
├──────────────────────────── núcleo Rust (no_std + alloc) ───────────────┤
│  vela-cookies   vela-shield   vela-tabs   vela-vault   vela-url         │
│        ▲ API C: crates/vela-ffi (libvela_core.a) para o motor C do Pulsar │
├──────────────────────────── plataforma ─────────────────────────────────┤
│  vela-platform:  Pulsar (syscalls)  │  Linux (std)  │  Windows (std+TPM/DPAPI) │
└──────────────────────────────────────────────────────────────────────────┘
```

Regras:

- **Núcleo sem `std`.** Os crates do núcleo usam só `core` + `alloc` e recebem o tempo
  como parâmetro (`now`). Assim rodam iguais no kernel novo e nos SOs atuais,
  e os testes são determinísticos.
- **Uma única porta para o SO.** Tudo o que depende do sistema passa por
  `vela-platform` (relógio, entropia, cofre de chaves; depois: sockets,
  arquivos, janela).
- **Segredos dentro de `Zeroizing`.** Toda função que devolve um segredo o
  entrega numa estrutura que se apaga sozinha. Pela API C, o segredo volta por
  `vela_secret_free`.

## Fluxo de uma página

```
apps/vela    Tab::load(url)
  ├─ vela_shield::clean_url     tira utm_*/fbclid/gclid
  └─ net::fetch (pool de 8 threads; a entrega volta à thread principal)
vela-net     Client::fetch      (também a cada redirecionamento)
  ├─ Shield                     rastreador? -> erro "bloqueado pelo Shield", sem conexão
  ├─ pote de cookies            Cookie: ... decifrado só aqui, num buffer que se apaga
  └─ TLS 1.3 (rustls) ...       Set-Cookie: cifrado ao entrar no pote
apps/vela    html_done
  ├─ dom::parse_html            -> folhas (<link>) pedidas em paralelo
  ├─ Js::new (QuickJS)          -> scripts pré-baixados em paralelo
  ├─ imagens / fontes           decodificadas nos workers (image, resvg, woff)
  ├─ primeira pintura           css::style_doc -> layout::layout_doc -> paint::paint
  └─ scripts, um por volta do laço; depois DOMContentLoaded/load e timers
document.cookie               Host::cookie -> pote com Access::Script (nunca HttpOnly)
```

O motor roda numa thread só (DOM em `Rc<RefCell<Doc>>`); só downloads e
decodificação vão para o pool. O JS fala com o navegador pelo trait
`js::Host`, cujas chamadas só mexem em células curtas (navegação pedida,
rolagem, título); a aplicação trata tudo no laço, nunca no meio de um script.

## Abas

`vela-tabs` decide e o motor executa as `Action`s:

| Estado | Timers | JS/rede | Layout/pintura | Memória |
|---|---|---|---|---|
| `Active` | livres | sim | sim | DOM completo |
| `Background` | ≥ 1 s entre disparos (sem limite se toca áudio) | sim | não | DOM completo |
| `Frozen` (5 min ociosa) | parados | não | não | DOM completo |
| `Discarded` (30 min, memória acima do orçamento ou pressão do SO) | — | — | — | só o `Snapshot` (URL, título, rolagem, histórico) |

Nunca são descartadas: a aba ativa, as fixadas, as que tocam áudio e as que têm
formulário preenchido e não enviado. Ao restaurar uma sessão, todas as abas voltam
descartadas e só a ativa carrega.

**Como o navegador guarda as abas** (`apps/vela/src/page.rs`): cada `Tab` é
dona da sua página viva: DOM, runtime QuickJS próprio, conjunto de imagens,
folhas, fila de scripts, histórico e rolagem. Nada é copiado ao trocar de aba;
o estilo e o layout são refeitos para a nova (uns poucos ms). Regras:

- as entregas da rede vão para a caixa de entrada da aba dona (`Delivery`); só
  a aba ativa as processa, então uma aba em segundo plano fica congelada e
  continua de onde parou ao voltar (inclusive HTML que chegou com ela atrás);
- gerações de página e de navegação descartam entregas atrasadas;
- cada aba é um `Owner` do pool: navegar cancela o que ela ainda tinha na fila;
- nunca se troca de aba durante um script: `window.open`, `target=_blank` e
  `Ctrl+clique` passam pela navegação pendente, tratada no laço.

A sessão (abas abertas) é gravada cifrada no perfil ao fechar e volta com
restauração preguiçosa: só a aba ativa carrega.

## Portabilidade

| | Pulsar OS | Linux | Windows |
|---|---|---|---|
| Navegador Rust (`apps/vela`) | quando houver `std` no Pulsar ([ROADMAP](ROADMAP.md)) | `cargo build -p vela` (X11/Wayland) | alvo `x86_64-pc-windows-gnu` (o QuickJS precisa de GCC), um `.exe` só |
| Núcleo Rust | `cargo pulsar` (`x86_64-unknown-none`, sem SSE) | `cargo build` | `cargo build` |
| Motor C (legado) | `make` + SDK do Pulsar | `Makefile.host` + SDL2 | `Makefile.host` + SDL2 (MinGW) |
| Chave mestra | efêmera (até existir o cofre no kernel) | `master.key` 0600 | `master.key` via TPM + DPAPI |

O núcleo exige do Pulsar apenas `malloc`, `free`, `sys_time_ms`, `sys_rtc`,
`sys_getrandom`, `sys_yield` e `sys_exit` (ver [PULSAR.md](PULSAR.md)).
