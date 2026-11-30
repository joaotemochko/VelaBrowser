# Arquitetura

## Camadas

```
┌──────────────────────────── interface (UI) ─────────────────────────────┐
│  barra, abas, painel do Shield            legacy/engine-c/src/ui (C)    │
├──────────────────────────── motor ──────────────────────────────────────┤
│  rede · TLS · DOM · CSS · layout · pintura · fontes · JS (QuickJS)       │
│  hoje: legacy/engine-c (C)        →  futuro: crates/vela-* (Rust)       │
├──────────────────────────── núcleo Rust (no_std + alloc) ───────────────┤
│  vela-cookies   vela-shield   vela-tabs   vela-vault   vela-url         │
│        ▲ API C: crates/vela-ffi (libvela_core.a + vela_core.h)          │
├──────────────────────────── plataforma ─────────────────────────────────┤
│  vela-platform:  Pulsar (syscalls)  │  Linux (std)  │  Windows (std+DPAPI) │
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

## Fluxo de um pedido (motor C atual)

```
main.c  load(url)
  └─ vela_shield_clean_url      tira utm_*/fbclid/gclid
  └─ req_new                    guarda o documento de topo (req->top) e o tipo (req->rtype)
net.c   job_start               (também a cada redirecionamento)
  ├─ vela_shield_check          rastreador? -> falha "Bloqueado pelo Vela Shield"
  ├─ vela_cookies_get           Cookie: ... (decifrado só aqui) -> vela_secret_free
  └─ ... TCP/TLS ...
        job_finish
          └─ vela_cookies_set   para cada Set-Cookie (cifrado ao entrar no pote)
js.c    document.cookie         vela_cookies_get(..., VELA_ACCESS_SCRIPT) (sem HttpOnly)
```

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

**Pré-requisito no motor:** trocar os globais de `main.c` (`doc`, `shown`,
`hist`, `scroll_y`, fila de scripts) por uma `struct Page` por aba. Esse é o
primeiro item da fase 1 do [roteiro](ROADMAP.md).

## Portabilidade

| | Pulsar OS | Linux | Windows |
|---|---|---|---|
| Núcleo Rust | `cargo pulsar` (`x86_64-unknown-none`, sem SSE) | `cargo build` | `cargo build` (MSVC) |
| Motor C | `make` + SDK do Pulsar | precisa de um backend de janela/sockets | idem |
| Chave mestra | efêmera (até existir o cofre no kernel) | `master.key` 0600 | `master.key` via TPM + DPAPI |

O núcleo exige do Pulsar apenas `malloc`, `free`, `sys_time_ms`, `sys_rtc`,
`sys_getrandom`, `sys_yield` e `sys_exit` (ver [PULSAR.md](PULSAR.md)).
