# Segurança dos cookies de sessão

O objetivo é que **um backdoor no computador não consiga roubar as sessões
do usuário**. O caso típico é um infostealer rodando com o mesmo usuário do
Windows ou do Linux, sem direitos de administrador. Este documento diz como
o Vela se defende, o que foi medido e o que ainda falta.

## Como um infostealer rouba sessões (e o que o Vela faz)

| Técnica do backdoor | Navegador comum | Vela |
|---|---|---|
| Copiar o arquivo de cookies e decifrar com a DPAPI do usuário | funciona | **cookies de sessão/login nunca vão para o disco** (salvo sites marcados como "manter conectado") |
| Levar o arquivo + a chave mestra da DPAPI para outra máquina | funciona | a chave do Vela também é cifrada pelo **TPM** desta máquina: fora dela, o arquivo não abre |
| Ler a memória do navegador (`OpenProcess` + `ReadProcessMemory`, `/proc/<pid>/mem`) | funciona | **DACL do processo** nega a abertura (Windows); `PR_SET_DUMPABLE=0` (Linux) |
| Mesmo lendo a memória: varrer o heap atrás de cookies | acha em claro | valores **cifrados** no heap; a chave fica em **páginas travadas e sem acesso** (`PAGE_NOACCESS`/`PROT_NONE`) fora do uso |
| Injetar DLL / thread no navegador para ler por dentro | funciona | DACL das threads, **só DLLs assinadas pela Microsoft**, AppInit/hooks desligados, sem código dinâmico |
| Core dump / arquivo de hibernação / swap com cookies | possível | sem core dumps; páginas da chave travadas na RAM e fora de dumps (`MADV_DONTDUMP`) |
| XSS lendo `document.cookie` | depende do site | `HttpOnly` nunca chega ao JS |

## Camadas, de fora para dentro

```
disco      cookies.vela  = XChaCha20-Poly1305( pote )             só cookies não sensíveis
           historico.vela= XChaCha20-Poly1305( histórico )        mesma chave do perfil
           master.key    = DPAPI( verif · TPM_RSA( chave ) )       Windows ("TPM + DPAPI")
                         = vínculo machine-id+UID, arquivo 0600    Linux (por enquanto)
processo   DACL restrita + mitigações (Windows) | não-dumpável (Linux)
memória    chave do pote: página travada, PAGE_NOACCESS, entre páginas-guarda
           valores: cifrados um a um, AAD = domínio|caminho|nome|partição
uso        texto claro só dentro de Zeroizing, durante a montagem do "Cookie:"
```

### 1. Sessões fora do disco (`SessionPersistence`)

Um cookie é **sensível** quando é `HttpOnly`, usa os prefixos `__Host-` ou
`__Secure-`, ou tem nome típico de sessão (`sess`, `sid`, `auth`, `token`,
`jwt`, `login`, `csrf`...). Cookies sensíveis ficam só na memória
protegida. Ao fechar o navegador, as sessões terminam, **exceto** nos sites
que o usuário marcar como "manter conectado" (`vela_cookies_remember_site`).

| Política | Comportamento |
|---|---|
| `RememberedSites` (padrão) | sessões no disco só para os sites lembrados |
| `Never` | nenhuma sessão vai para o disco |
| `Always` | igual aos outros navegadores (menos seguro) |

O custo é fazer login de novo depois de reiniciar, nos sites não lembrados.
É a mesma troca que o modo "limpar cookies ao sair" do Firefox faz, só que
aplicada apenas às sessões, sem perder as preferências dos sites.

### 2. Chave mestra presa ao TPM (Windows)

`master.key` (formato v2) = `VELAKEY2` · flags · `DPAPI(TPM_RSA(chave))`.
A chave RSA-2048 é criada no Microsoft Platform Crypto Provider e **não é
exportável**. Isso derruba o roubo offline (arquivo + senha do usuário ou chave
de backup do domínio), porque decifrar exige o chip desta máquina. Sem TPM, o
Vela usa só DPAPI. Arquivos v1 são migrados automaticamente.

### 3. Processo endurecido (`vela_core_harden`)

Windows: DACL do processo e das threads com `SYNCHRONIZE`,
`QUERY_LIMITED_INFORMATION` e `TERMINATE` para o próprio usuário. A ACE
`OWNER RIGHTS` tira do dono o direito implícito de reescrever a DACL. Além disso,
as mitigações `MicrosoftSignedOnly`, `DisableExtensionPoints`,
`NoRemoteImages`/`NoLowMandatoryLabelImages`/`PreferSystem32` e `ProhibitDynamicCode`.

Linux: `PR_SET_DUMPABLE=0` e `RLIMIT_CORE=0`.

### 4. Chave em memória protegida (`secmem::LockedKey`)

Layout `[guarda][chave][guarda]`. A página da chave fica travada na RAM e sem
nenhuma permissão. Ela só vira somente-leitura durante uma cifragem, sob uma
trava, e volta a `NOACCESS` logo depois. O cifrador recria o estado da chave a
cada operação e apaga a cópia ao terminar.

## Resultados medidos (`vela-tool security`, Windows 11)

```
1) Sem endurecer o processo:
     abrir o processo: permitido
     heap:LEU (33 bytes, segredo encontrado)      <- o que um navegador comum expõe
     chave:falhou (erro 299)                      <- página NOACCESS: nem assim lê
2) Depois de vela_core_harden():
     abrir o processo: NEGADO (erro 5)
```

Rode `vela-tool security` (ou `scripts/build.ps1 -Security`,
`scripts/build.sh --security`) para repetir. Os testes automáticos cobrem
sessões fora do disco, reabertura do perfil, migração v1→v2, TPM e páginas
`NOACCESS` (verificadas por `VirtualQuery`).

## O `vela.exe` em outros PCs: TPM e perfil

**O executável não leva chave nenhuma.** A chave é criada na primeira vez que o
Vela abre, **em cada PC e para cada usuário**:

```
PC da Maria, conta "maria"                 PC do João, conta "joao"
  TPM da Maria: chave RSA "Vela-Master-      TPM do João: outra chave RSA,
  Wrap-v1" (por usuário, não exportável)     gerada no chip dele
  master.key = DPAPI_maria( verif ·          master.key = DPAPI_joao( verif ·
               TPM_maria(chave A) )                       TPM_joao(chave B) )
  cookies/histórico cifrados com A           cookies/histórico cifrados com B
```

| Situação | O que o Vela faz |
|---|---|
| Distribuir o mesmo `vela.exe` | cada pessoa ganha a própria chave, no próprio TPM. Nada do PC de quem compilou vai junto: o binário foi conferido e não contém caminhos nem nome de usuário |
| Copiar a pasta do perfil para outro PC | o Vela de lá **não abre** cookies nem histórico: a DPAPI recusa, ou o TPM não tem a chave, ou decifra sem dar erro mas a **verificação da chave** (SHA-256 truncado) não confere. O perfil copiado vai, intacto, para `bloqueado-<data>/` e um perfil novo, preso ao TPM local, é criado (`VELA_INIT_FOREIGN_LOCKED`) |
| Outra conta do Windows no mesmo PC | a DPAPI é de outra conta: bloqueado do mesmo jeito |
| PC sem TPM | só DPAPI (ainda presa a usuário + PC, mas a DPAPI pode ser aberta offline com a senha do usuário; com TPM, não) |
| TPM ocupado ou reiniciando | sessão só em memória, **sem tocar no disco** (`VELA_INIT_MEMORY_ONLY`), para nunca bloquear um perfil legítimo por engano |
| TPM limpo / Windows reinstalado | o perfil antigo vira "de outro PC" e é bloqueado; as sessões terminam, como esperado |
| Linux (ainda sem TPM) | chave vinculada a `/etc/machine-id` + UID: uma cópia em outro PC ou conta é bloqueada. Não é segredo contra quem já está nesse PC (para isso: TPM, no roteiro) |

Testes automáticos: `foreign_tpm_profile_is_locked_not_opened` simula o "outro PC"
com outra chave de TPM real, e `foreign_user_profile_is_locked` simula outra conta.
O histórico usa o mesmo mecanismo dos cookies (`vela_profile_save`), então ele é
bloqueado junto.

## Limites (o que **ainda não** está garantido)

1. **Administrador/root** ou `SeDebugPrivilege` passam por cima da DACL e do
   `PR_SET_DUMPABLE`. Contra eles, só um cofre no kernel ajuda (Pulsar, abaixo).
2. **Sites "manter conectado"**: o backdoor do mesmo usuário ainda pode
   chamar DPAPI e TPM como o usuário e abrir o arquivo. A defesa é um
   **serviço intermediário** (*broker*), como a *App-Bound Encryption* do
   Chrome: um serviço do sistema que só desembrulha a chave para o executável
   assinado do Vela. Está no roteiro.
3. **Linux** ainda guarda a chave em arquivo `0600`, sem TPM (próximo passo:
   `tpm2-tss` ou Secret Service).
4. **No fio**, o cookie vai dentro do TLS: um servidor comprometido, ou um
   cookie copiado durante o envio, ainda vale em outra máquina. A solução
   definitiva é **DBSC** (sessões presas ao dispositivo), que depende de o
   site suportar.
5. Enquanto o navegador está aberto, as threads criadas **depois** do
   endurecimento precisam de `protect_new_threads()`. A DACL do processo já
   barra a injeção de código, então isso é defesa em profundidade.

### No Pulsar OS

O kernel pode fechar os limites 1 e 2 de vez. Basta guardar a chave e entregá-la
só ao executável do Vela, verificado por hash, e oferecer páginas que nenhum outro
processo mapeia. A proposta está em [PULSAR.md](PULSAR.md).
