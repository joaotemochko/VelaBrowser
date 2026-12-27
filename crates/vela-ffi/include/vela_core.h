/* vela_core.h — API C do nucleo Rust do Vela (libvela_core.a).
 *
 * Cookies cifrados (RFC 6265bis, particionados por site) e o Vela Shield
 * (bloqueador de rastreadores). Seguro para chamar da thread principal e da
 * thread de rede ao mesmo tempo.
 *
 * Compilar a biblioteca:
 *   Pulsar OS:      cargo pulsar           (alias em .cargo/config.toml)
 *   Linux/Windows:  cargo build -p vela-ffi --release
 */
#ifndef VELA_CORE_H
#define VELA_CORE_H
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* ------------------------------------------------------------------ ciclo */
/* profile_dir NULL = perfil efemero (navegacao privada).
 * Devolve -1 (falha) ou um VELA_INIT_*:
 *   OK             perfil aberto
 *   FOREIGN_LOCKED o perfil era de OUTRO PC (outro TPM) ou de outro usuario:
 *                  cookies e historico dele foram bloqueados (movidos, intactos,
 *                  para <perfil>/bloqueado-<data>/) e um perfil novo foi criado
 *   MEMORY_ONLY    cofre do SO indisponivel agora (TPM ocupado): sessao so em
 *                  memoria, nada no disco foi tocado */
enum { VELA_INIT_OK = 0, VELA_INIT_FOREIGN_LOCKED = 1, VELA_INIT_MEMORY_ONLY = 2 };
int  vela_core_init(const char* profile_dir);
/* grava os cookies persistentes, cifrados (chame de tempos em tempos) */
int  vela_core_flush(void);
void vela_core_shutdown(void);
/* Linux/Windows: protege o processo contra outros programas do mesmo
 * usuario (leitura de memoria, injecao de DLL/thread, core dumps). Chame no
 * inicio do main, antes de criar threads. Devolve as protecoes aplicadas. */
int  vela_core_harden(void);

/* ---------------------------------------------------------------- cookies */
enum {
    VELA_ACCESS_SUBRESOURCE   = 0,     /* imagem, script, CSS, fetch... */
    VELA_ACCESS_NAVIGATION    = 1,     /* documento de topo da aba */
    VELA_ACCESS_SCRIPT        = 2,     /* document.cookie (nunca ve HttpOnly) */
    VELA_ACCESS_UNSAFE_METHOD = 0x10   /* somar se o metodo nao e GET/HEAD */
};

/* motivos de recusa de vela_cookies_set (0 = aceito) */
enum {
    VELA_COOKIE_OK = 0,
    VELA_COOKIE_MALFORMED, VELA_COOKIE_HTTPONLY_FROM_SCRIPT, VELA_COOKIE_FOREIGN_DOMAIN,
    VELA_COOKIE_PUBLIC_SUFFIX, VELA_COOKIE_SECURE_ON_HTTP, VELA_COOKIE_SAMESITE_NONE_INSECURE,
    VELA_COOKIE_CROSS_SITE, VELA_COOKIE_THIRD_PARTY_BLOCKED, VELA_COOKIE_PREFIX,
    VELA_COOKIE_SHADOWS_SECURE, VELA_COOKIE_OVERWRITE_HTTPONLY, VELA_COOKIE_CRYPTO
};

/* Valor do cabecalho "Cookie:" para `url` dentro da aba cujo documento de
 * topo e `top_url`. NULL se nao ha cookies. O texto contem segredos:
 * libere SEMPRE com vela_secret_free (apaga antes de liberar). */
char* vela_cookies_get(const char* url, const char* top_url, int access);
/* Aplica um Set-Cookie (ou atribuicao a document.cookie). */
int   vela_cookies_set(const char* url, const char* top_url, int access, const char* header);
/* 0 particionar terceiros (padrao), 1 bloquear terceiros, 2 permitir */
void  vela_cookies_set_third_party(int mode);
void  vela_cookies_clear_site(const char* site);
/* "Manter conectado": sem isso, cookies de sessao/login (HttpOnly, __Host-,
 * nomes de sessao) ficam so na memoria e nunca vao para o disco. */
void  vela_cookies_remember_site(const char* site, int on);
void  vela_secret_free(char* p);

/* ------------------------------------------------- arquivos do perfil */
/* Dados cifrados no perfil (historico, sessao de abas): <perfil>/<name>.vela,
 * presos a chave deste PC/usuario. name: [a-z0-9_-]{1,40}. 0 = ok. */
int            vela_profile_save(const char* name, const unsigned char* data, size_t len);
/* NULL se nao existe, foi adulterado ou e de outro PC. Liberar com vela_buffer_free. */
unsigned char* vela_profile_load(const char* name, size_t* out_len);
void           vela_buffer_free(unsigned char* p, size_t len);

/* ----------------------------------------------------------------- shield */
enum {
    VELA_RT_OTHER = 0, VELA_RT_DOCUMENT, VELA_RT_SUBDOCUMENT, VELA_RT_STYLESHEET,
    VELA_RT_SCRIPT, VELA_RT_IMAGE, VELA_RT_FONT, VELA_RT_MEDIA, VELA_RT_XHR,
    VELA_RT_WEBSOCKET, VELA_RT_PING
};
/* 1 = bloquear o pedido */
int      vela_shield_check(const char* url, const char* top_url, int rtype);
uint64_t vela_shield_blocked_count(void);
/* soma uma lista EasyList/EasyPrivacy/hosts; devolve as regras aceitas */
int      vela_shield_add_list(const char* text, size_t len);
/* enabled 0 = pausar o Shield neste site */
void     vela_shield_set_site(const char* site, int enabled);
/* URL sem utm_*, fbclid, gclid...; NULL se nada mudou (vela_secret_free) */
char*    vela_shield_clean_url(const char* url);

/* ------------------------------------------------------------------ abas */
/* Politica das abas (crates/vela-tabs): o motor guarda as paginas, o nucleo
 * decide quem fica ativa e quando congelar/descartar por memoria. Toda
 * chamada enfileira acoes; retire-as com vela_tabs_poll. */
enum { VELA_TAB_FREEZE = 1, VELA_TAB_THAW = 2, VELA_TAB_DISCARD = 3, VELA_TAB_RESTORE = 4 };
enum { VELA_TABF_LOADING = 1, VELA_TABF_AUDIBLE = 2, VELA_TABF_FORM_DIRTY = 4, VELA_TABF_PINNED = 8 };
uint32_t vela_tabs_open(int background, uint64_t now_ms);
void     vela_tabs_activate(uint32_t id, uint64_t now_ms);
uint32_t vela_tabs_close(uint32_t id, uint64_t now_ms);   /* devolve a nova ativa (0 = nenhuma) */
uint32_t vela_tabs_active(void);
int      vela_tabs_count(void);
int      vela_tabs_index(uint32_t id);                    /* posicao na barra, -1 se nao existe */
uint32_t vela_tabs_at(int index);
void     vela_tabs_set_info(uint32_t id, uint64_t mem_bytes, int flags);
void     vela_tabs_restored(uint32_t id);
void     vela_tabs_tick(uint64_t now_ms, int memory_pressure);
int64_t  vela_tabs_timer_ms(uint32_t id);                 /* 0 livre, >0 intervalo minimo, -1 pausado */
int      vela_tabs_poll(uint32_t* id, int* action);       /* 1 = ha acao */

#ifdef __cplusplus
}
#endif
#endif
