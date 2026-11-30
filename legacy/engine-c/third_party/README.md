# Dependências de terceiros do motor C

Elas **não** são versionadas aqui; coloque-as nestas pastas antes de rodar `make`:

| Pasta | Projeto | Usado por |
|---|---|---|
| `bearssl/` | [BearSSL](https://bearssl.org) (`inc/`, `build/libbearssl.a`) | `src/net/tls.c`, `generated/certs.c` |
| `quickjs/` | [QuickJS](https://bellard.org/quickjs/) (`quickjs.h`, `libquickjs.a`) | `src/js/js.c` |
| `stb/` | [stb](https://github.com/nothings/stb): `stb_image.h`, `stb_truetype.h` | `src/paint/image.c`, `src/text/font.c` |
| `nanosvg/` | [nanosvg](https://github.com/memononen/nanosvg): `nanosvg.h`, `nanosvgrast.h` | `src/paint/image.c` |

O `pulsar.h` (syscalls, janelas, threads) vem do SDK do Pulsar OS — veja
`PULSAR_SDK` no `Makefile`.

Plano: cada uma dessas dependências sai quando o módulo correspondente for
portado para Rust (ver `docs/ROADMAP.md`). BearSSL é a primeira, porque não
tem TLS 1.3.
