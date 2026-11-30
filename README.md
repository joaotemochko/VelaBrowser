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

## Estado

O Vela está migrando de **C para Rust**: veja a [análise](docs/ANALISE.md) e o [roteiro](docs/ROADMAP.md).

| Parte | Linguagem | Situação |
|---|---|---|
| Núcleo de privacidade (cookies, Shield, cofre de chaves, endurecimento) | Rust | pronto, já ligado ao motor C |
| Rede (HTTP/1.1, TLS 1.3 com rustls, keep-alive, Happy Eyeballs) | Rust | pronto no Linux/Windows; testado em 15 sites reais |
| Gerenciador de abas | Rust | pronto (política e testes); falta ligar ao motor, que ainda tem um documento global só |
| Camada de plataforma (Pulsar / Linux / Windows) | Rust | relógio, entropia e cofre de chaves |
| Motor (HTML, CSS, layout, pintura, JS, rede, TLS) | C (legado) | funciona no Pulsar; vai ser portado módulo a módulo |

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
  vela-ffi/             API C (libvela_core.a + include/vela_core.h) para o motor legado
apps/
  vela-tool/            CLI: abre sites reais, testa o Shield, audita a segurança dos cookies
scripts/                build.ps1 (Windows) e build.sh (Linux)
legacy/engine-c/        motor C atual (Pulsar OS), organizado por subsistema
  include/  src/{base,net,dom,style,layout,paint,text,js,ui}/  generated/  link/  third_party/
docs/                   análise, arquitetura, segurança, roteiro, contrato com o Pulsar
```

## Compilar

**Windows** (precisa do Build Tools do Visual Studio com C++):

```powershell
.\scripts\build.ps1 -InstallRust     # primeira vez: instala o Rust se faltar
.\scripts\build.ps1                  # release + testes  ->  dist\windows-x64\
.\scripts\build.ps1 -All             # + lint, Pulsar, auditoria de segurança, sites reais
```

**Linux** (precisa de `build-essential`/`gcc`):

```sh
scripts/build.sh --install-rust       # primeira vez
scripts/build.sh                      # release + testes  ->  dist/linux-x64/
scripts/build.sh --all
```

Opções comuns: `-Lint/--lint`, `-Pulsar/--pulsar` (núcleo sem std para o
Pulsar OS), `-Security/--security`, `-Sites/--sites`, `-NoTest/--no-test`,
`-DebugBuild/--debug`.

O que sai em `dist/`: `vela-tool`, a biblioteca do núcleo (`vela_core.lib` no
Windows, `libvela_core.a` no Linux e no Pulsar) e o cabeçalho `vela_core.h`.

```sh
vela-tool sites                       # abre 15 sites reais e confere se nada quebrou
vela-tool load https://g1.globo.com -v
vela-tool security                    # simula um backdoor tentando ler a memória
vela-tool shield check https://www.google-analytics.com/analytics.js --top https://g1.globo.com
```

Motor C no Pulsar: `make -C legacy/engine-c PULSAR_SDK=...` (dependências em
[legacy/engine-c/third_party](legacy/engine-c/third_party/README.md)).

## Documentação

- [Análise do código](docs/ANALISE.md): o que o motor C faz bem, os problemas encontrados e por que Rust
- [Arquitetura](docs/ARQUITETURA.md): camadas, fluxo de um pedido, portabilidade
- [Segurança dos cookies](docs/SEGURANCA.md): defesas contra backdoors, resultados medidos e limites
- [Roteiro](docs/ROADMAP.md): ordem do porte para Rust
- [Contrato com o Pulsar OS](docs/PULSAR.md): syscalls exigidas e proposta de cofre de chaves no kernel
- [Motor C legado](legacy/engine-c/README.md)

## Licença

MIT. Veja [LICENSE](LICENSE).
