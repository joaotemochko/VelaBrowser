# Contrato com o Pulsar OS

## O que o núcleo Rust exige hoje

`libvela_core.a` (gerada por `cargo pulsar`) tem só estas referências externas:

| Símbolo | Assinatura esperada | Uso |
|---|---|---|
| `malloc`, `free` | libc do userspace, alinhamento ≥ 16 | alocador global do Rust |
| `memcpy`, `memmove`, `memset`, `memcmp`, `strlen` | libc (ou as do `compiler_builtins`) | |
| `sys_time_ms` | `u64 sys_time_ms(void)` | relógio monotônico |
| `sys_rtc` | `u64 sys_rtc(void)`: segundos Unix | validade de cookies |
| `sys_getrandom` | `sys_getrandom(void* buf, u64 n)`: ≠ 0 = ok; `(NULL, 0)` diz se há entropia | nonces e chaves |
| `sys_yield` | `void sys_yield(void)` | espera da trava interna |
| `sys_exit` | `void sys_exit(void)`, não retorna | `panic` |

**Confira essas assinaturas com o `pulsar.h` real.** Elas foram deduzidas do
uso no motor C (`tls.c`, `js.c`, `main.c`).

O alvo é `x86_64-unknown-none`: código sem SSE e com ponto flutuante por
software, igual ao userspace atual do Vela. Por isso o
`.cargo/config.toml` força as implementações portáveis de ChaCha20 e Poly1305.

## Proposta: cofre de chaves no kernel

Hoje a chave mestra do Pulsar é **efêmera**: os cookies ficam cifrados, mas
morrem ao fechar o navegador. Para ter cookies persistentes e ainda mais
proteção do que no Windows e no Linux, o kernel pode oferecer:

```c
/* Devolve a chave de 32 bytes do slot para o executável que chama.
 * Na primeira chamada o kernel gera a chave (virtio-rng), guarda-a selada
 * (TPM, se houver, ou cifrada com a chave de disco do sistema) e a amarra
 * ao hash do executável que a criou. Outro binário recebe -EPERM. */
i64 sys_key_get(u32 slot, u8 out[32]);
```

- **Amarrada ao executável:** um malware no mesmo usuário não consegue a chave
  só por chamar a syscall. É o que a *App-Bound Encryption* do Chrome tenta
  fazer no Windows com um serviço à parte.
- **Atualização do navegador:** o kernel aceita um novo hash quando o novo
  executável está assinado pela mesma chave de publicação.
- Com isso, `vela-platform/src/pulsar.rs` troca o `EphemeralKeyStore` por um
  `KernelKeyStore` de cerca de 10 linhas, e o motor passa a chamar
  `vela_core_init("/perfil")`.

Para o DBSC (fase 2 do roteiro), a mesma interface pode ganhar
`sys_key_sign(slot, msg, sig)`, uma chave de assinatura que nunca sai do kernel.

## Para rodar o ecossistema Rust

Ver "`std` no Pulsar" no [roteiro](ROADMAP.md). O mínimo para uma `std` são
threads, futex, tempo, sockets, arquivos e `getrandom`, e o Pulsar já tem quase
tudo isso.
