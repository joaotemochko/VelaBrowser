# Vela

Navegador moderno, inspirado no Chrome e no Firefox, feito para o **Pulsar OS**
(kernel próprio) e também para **Linux** e **Windows**.

Diferenciais:

- **Vela Shield**: bloqueia rastreadores antes de qualquer conexão ser aberta.
  Entende listas EasyList/EasyPrivacy/uBlock e arquivos hosts, e remove
  `utm_*`, `fbclid`, `gclid` e parâmetros parecidos das URLs.
- **Cookies de sessão blindados contra backdoors**: todo valor fica cifrado
  (XChaCha20-Poly1305) e preso ao site dono dele. A chave fica em memória
  travada e sem acesso, e no disco é protegida por TPM + DPAPI. Cookies de
  login nunca vão para o disco, salvo nos sites marcados como "manter
  conectado". O processo é endurecido para que outros programas do mesmo
  usuário não leiam sua memória. Os cookies de terceiros ficam isolados por site.
- **Abas otimizadas**: abas em segundo plano têm timers limitados, são
  congeladas e, se a memória apertar, descartadas. Elas voltam na hora a partir
  de um snapshot, e uma sessão restaurada só carrega a aba que você abrir.

## Usar o navegador

```powershell
.\scripts\build.ps1 -Run          # Windows: gera e abre dist\windows-x64\vela.exe
```
```sh
scripts/build.sh --run              # Linux: gera e abre dist/linux-x64/vela
```

O `vela.exe` é **um arquivo só**, todo em Rust (o único C é o QuickJS): motor, núcleo, TLS e janela.
Ele depende apenas de DLLs que todo Windows 10/11 tem, então pode ser copiado
para outro PC e rodar sem instalar nada. Lá, ele cria **a própria chave**, no TPM
daquele PC ([como funciona](docs/SEGURANCA.md#o-velaexe-em-outros-pcs-tpm-e-perfil)).

| | |
|---|---|
| Abas | `Ctrl+T` nova, `Ctrl+W` fechar, `Ctrl+Tab` / `Ctrl+Shift+Tab` alternar, `Ctrl+1`…`Ctrl+8` ir para a aba, `Ctrl+9` última; botão do meio na aba fecha |
| Links | `Ctrl+clique` ou botão do meio: abre em aba nova em segundo plano; `target="_blank"` e `window.open` abrem em aba nova |
| Barra de endereço | `Ctrl+L` ou `F6`; uma palavra solta vira pesquisa |
| Recarregar / voltar / início | `F5` ou `Ctrl+R` / `Alt+←`, `Backspace` ou o botão "voltar" do mouse / `Alt+Home` |
| Colar | `Ctrl+V` na barra ou num campo |
| Sessão | as abas abertas voltam na próxima vez (cifradas no perfil); só a ativa carrega, as outras quando forem clicadas |
| Páginas internas | `vela:historico`, `vela:sobre` |
| Navegação privada | `vela.exe --privado` (nada é gravado) |
| Abrir um endereço | `vela.exe https://exemplo.com` |
| Perfil | Windows `%LOCALAPPDATA%\Vela\Perfil`, Linux `~/.local/share/vela/perfil`: chave, cookies, histórico e sessão, tudo cifrado |
| Diagnóstico | `--console` mostra o log; `--log arquivo` grava o log; `--captura tela.png` (ou `.bmp`) `[--espera ms] [--rolar px]` carrega a página sem abrir janela, salva a tela e sai |

## Estado

O navegador de Windows/Linux é **todo em Rust** desde a versão 0.2: o motor C
foi portado inteiro (veja a [análise](docs/ANALISE.md) e o [roteiro](docs/ROADMAP.md)).
O único código C que sobrou é o **QuickJS** (o interpretador de JavaScript), atrás de
bindings em `crates/vela-engine/src/js`.

| Parte | Onde | Situação |
|---|---|---|
| **Navegador** (`vela.exe` / `vela`): janela, abas, barra, sessão, histórico | `apps/vela` (winit + softbuffer) | **funciona**; testado no Windows 11, Linux pela CI |
| Motor: HTML, CSS (cascata, Flex, Grid, tabelas), layout, pintura, fontes, imagens, SVG | `crates/vela-engine` | portado do C; mesmas capturas do motor antigo nos sites testados |
| JavaScript | QuickJS (C) via FFI | 53 de 53 APIs da página de teste |
| Rede | `vela-net` (rustls, TLS 1.3) | todo pedido passa pelo Shield e pelo pote de cookies cifrado |
| Núcleo de privacidade (cookies, Shield, cofre de chaves, endurecimento) | `vela-cookies`, `vela-shield`, `vela-platform`, `vela-vault` | pronto |
| Abas | `vela-tabs` + `apps/vela` | cada aba guarda a página viva; só a ativa roda; abas ociosas são descartadas por memória |
| Pulsar OS | `vela-ffi` (núcleo sem std) + `legacy/engine-c` | o motor C continua sendo o do Pulsar até a camada de plataforma Rust de lá ficar pronta |

Compatibilidade medida com as páginas de [tests/pages](tests/pages/README.md): 53 de 53 APIs
de JavaScript (inclui `Intl`, Web Components com `adoptedStyleSheets`, `Worker`,
módulos `data:`), CSS Grid completo, `aspect-ratio`, `object-fit`, alturas percentuais.

Limites conhecidos do motor: sem animações/transições CSS e `:hover`; `Worker`
roda na mesma thread; sem vídeo/áudio, AVIF e canvas 2D; texto dentro de SVG não
é desenhado; caracteres chinês/japonês/coreano dependem de uma fonte CJK instalada.

## Estrutura

```
Cargo.toml              workspace Rust
crates/
  vela-platform/        SO: relógio, entropia, cofre de chaves (Pulsar, Linux, Windows)
  vela-url/             URLs e "site" (eTLD+1, lista de sufixos públicos)
  vela-vault/           cifragem autenticada dos segredos do perfil
  vela-cookies/         pote de cookies RFC 6265bis, cifrado e particionado
  vela-shield/          bloqueador de rastreadores + limpeza de URLs
    lists/              lista embutida (sintaxe EasyList)
  vela-tabs/            ciclo de vida das abas (ativa, segundo plano, congelada, descartada)
  vela-net/             HTTP/HTTPS com Shield e cookies em todo pedido
  vela-engine/          motor de páginas: dom, css, layout (+grid), paint, text, net, js (QuickJS)
  vela-ffi/             API C (libvela_core.a + include/vela_core.h) para o motor C do Pulsar
apps/
  vela/                 O NAVEGADOR: janela, abas, barra de endereço, carga das páginas
  vela-tool/            CLI: abre sites reais, testa o Shield, audita a segurança dos cookies
scripts/                build.ps1 (Windows), build.sh (Linux), fetch-deps (QuickJS conferido por SHA-256)
third_party/quickjs/    baixado pelo build (fora do git)
tests/pages/            páginas de regressão (JS 53/53, Grid, CSS)
legacy/engine-c/        motor C antigo (ainda usado no Pulsar OS), organizado por subsistema
  include/  src/{base,net,dom,style,layout,paint,text,js,ui}/  generated/  link/  third_party/
docs/                   análise, arquitetura, segurança, roteiro, contrato com o Pulsar
```

## Compilar

**Windows**: precisa do Rust, de um `gcc` MinGW-w64 (ex.: TDM-GCC; só compila o QuickJS) e, para o `vela-tool` e os testes, do Build Tools do Visual Studio (C++). Testado com TDM-GCC 10.3:

```powershell
.\scripts\build.ps1 -InstallRust     # primeira vez: instala o Rust se faltar
.\scripts\build.ps1                  # release + testes  ->  dist\windows-x64\
.\scripts\build.ps1 -All             # + lint, páginas de teste (JS 53/53), Pulsar, auditoria, sites reais
```

**Linux**: `sudo apt install build-essential curl fonts-noto-core` (Fedora: `gcc curl google-noto-sans-fonts`). A janela usa X11 ou Wayland, carregados na hora:

```sh
scripts/build.sh --install-rust       # primeira vez
scripts/build.sh                      # release + testes  ->  dist/linux-x64/
scripts/build.sh --all
```

Opções comuns: `-Lint/--lint`, `-Pages/--pages` (tests/pages, exige python), `-Pulsar/--pulsar` (núcleo sem std para o
Pulsar OS), `-Security/--security`, `-Sites/--sites`, `-NoTest/--no-test`,
`-DebugBuild/--debug`.

O que sai em `dist/`: **`vela.exe`/`vela` (o navegador)**, `vela-tool` e o cabeçalho
`vela_core.h`. A única dependência em C, o QuickJS, é baixada na primeira compilação e
conferida por SHA-256 ([scripts/deps.txt](scripts/deps.txt)); o resto vem de crates Rust
(rustls, winit, softbuffer, image, resvg, ab_glyph).

```sh
vela-tool sites                       # abre 15 sites reais e confere se nada quebrou
vela-tool load https://g1.globo.com -v
vela-tool security                    # simula um backdoor tentando ler a memória
vela-tool shield check https://www.google-analytics.com/analytics.js --top https://g1.globo.com
```

Motor C no Pulsar: `scripts/fetch-deps.sh --legacy` e `make -C legacy/engine-c PULSAR_SDK=...`
(dependências em [legacy/engine-c/third_party](legacy/engine-c/third_party/README.md)).

## Documentação

- [Análise do código](docs/ANALISE.md): o que o motor C faz bem, os problemas encontrados e por que Rust
- [Arquitetura](docs/ARQUITETURA.md): camadas, fluxo de um pedido, portabilidade
- [Segurança dos cookies](docs/SEGURANCA.md): defesas contra backdoors, resultados medidos e limites
- [Roteiro](docs/ROADMAP.md): ordem do porte para Rust
- [Contrato com o Pulsar OS](docs/PULSAR.md): syscalls exigidas e proposta de cofre de chaves no kernel
- [Motor C legado](legacy/engine-c/README.md) (Pulsar OS)

## Licença

MIT. Veja [LICENSE](LICENSE).
