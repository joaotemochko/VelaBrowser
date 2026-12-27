/* pulsar.h (host) — a API do Pulsar OS que o motor do Vela usa, implementada
 * sobre Windows e Linux (SDL2 para janela/entrada, sockets do SO, threads).
 *
 * O motor inclui "pulsar.h" sem saber onde roda: no Pulsar vem o cabecalho
 * do SDK do kernel; aqui (VELA_HOST) vem este. Os codigos de tecla seguem o
 * evdev do Linux, como no Pulsar. */
#ifndef PULSAR_HOST_H
#define PULSAR_HOST_H
#include <stdint.h>
#include <stddef.h>

#define VELA_HOST 1

typedef uint8_t u8;   typedef int8_t i8;
typedef uint16_t u16; typedef int16_t i16;
typedef uint32_t u32; typedef int32_t i32;
typedef uint64_t u64; typedef int64_t i64;

/* ---------------------------------------------------------------- geometria */
typedef struct { i32 x, y, w, h; } Rect;
static inline Rect rect(i32 x, i32 y, i32 w, i32 h){ Rect r = { x, y, w, h }; return r; }
static inline int rect_has(Rect r, i32 x, i32 y){ return x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h; }
static inline Rect rect_and(Rect a, Rect b){
    i32 x0 = a.x > b.x ? a.x : b.x, y0 = a.y > b.y ? a.y : b.y;
    i32 x1 = a.x + a.w < b.x + b.w ? a.x + a.w : b.x + b.w, y1 = a.y + a.h < b.y + b.h ? a.y + a.h : b.y + b.h;
    Rect r = { x0, y0, x1 > x0 ? x1 - x0 : 0, y1 > y0 ? y1 - y0 : 0 };
    return r;
}

/* mistura de cores 0xRRGGBB com alfa 0..255 (libc do Pulsar) */
static inline u32 mix(u32 dst, u32 src, u32 a){
    if(a >= 255) return src & 0xFFFFFF;
    if(!a) return dst & 0xFFFFFF;
    a += a >> 7;                               /* 0..255 -> 0..256: o >>8 vira divisao exata nas pontas */
    /* R e B juntos e G separado: o deslocamento age por canal (sem vazar entre eles) */
    u32 rb = (((src & 0xFF00FF) * a + (dst & 0xFF00FF) * (256 - a)) >> 8) & 0xFF00FF;
    u32 g = (((src & 0x00FF00) * a + (dst & 0x00FF00) * (256 - a)) >> 8) & 0x00FF00;
    return rb | g;
}
void puts_(const char* s);                    /* escreve sem quebra de linha extra */
char* strndup(const char* s, size_t n);       /* o MinGW nao tem */

/* --------------------------------------------------------------- framebuffer */
/* pixels 0x00RRGGBB; `clip` limita todo desenho */
typedef struct { u32* base; i32 w, h, stride; Rect clip; } Fb;
void fb_set_clip(Fb* fb, Rect r);
void fb_fill(Fb* fb, Rect r, u32 rgb);
void fb_fill_a(Fb* fb, Rect r, u32 rgb, u32 alpha);
void fb_hline(Fb* fb, i32 x, i32 y, i32 w, u32 rgb, u32 alpha);
void fb_line(Fb* fb, i32 x0, i32 y0, i32 x1, i32 y1, i32 width, u32 rgb, u32 alpha);
void fb_round_rect(Fb* fb, Rect r, i32 radius, u32 rgb);
void fb_round_rect_a(Fb* fb, Rect r, i32 radius, u32 rgb, u32 alpha);
void fb_round_border(Fb* fb, Rect r, i32 radius, u32 rgb, u32 alpha);
void fb_disc(Fb* fb, i32 cx, i32 cy, i32 radius, u32 rgb, u32 alpha);
void fb_ring(Fb* fb, i32 cx, i32 cy, i32 radius, i32 thick, u32 rgb, u32 alpha);

/* ------------------------------------------------------------ texto da UI */
typedef struct { int px; int weight; } UiFont;
extern UiFont FONT_UI, FONT_SMALL, FONT_TITLE;
typedef struct {
    int dark;
    u32 win_bg, text, text2, text3, accent, ctrl_border, sep, hover, field_bg;
} Theme;
i32  text_width(const UiFont* f, const char* s);
i32  text_width_n(const UiFont* f, const char* s, int n);
void text_draw(Fb* fb, const UiFont* f, i32 x, i32 y, const char* s, u32 rgb);
void text_center(Fb* fb, const UiFont* f, Rect r, const char* s, u32 rgb);
void ui_button(Fb* fb, Rect r, const char* label, const Theme* th, int primary, int hover);
int  utf8_encode(u32 cp, char* out);

/* -------------------------------------------------------------- janela */
enum {
    KEY_ESC = 1, KEY_1 = 2, KEY_2, KEY_3, KEY_4, KEY_5, KEY_6, KEY_7, KEY_8, KEY_9, KEY_0,
    KEY_BACKSPACE = 14, KEY_TAB = 15, KEY_W = 17, KEY_R = 19, KEY_T = 20, KEY_ENTER = 28, KEY_A = 30,
    KEY_L = 38, KEY_V = 47, KEY_SPACE = 57,
    KEY_KPENTER = 96, KEY_HOME = 102, KEY_UP = 103, KEY_PGUP = 104, KEY_LEFT = 105, KEY_RIGHT = 106,
    KEY_END = 107, KEY_DOWN = 108, KEY_PGDN = 109, KEY_DELETE = 111
};
enum { MOD_SHIFT = 1, MOD_CTRL = 2, MOD_ALT = 4 };
enum { APP_MENU_NONE = 0, APP_MENU_RELOAD = 1, APP_MENU_CLEAR = 2 };

typedef struct {
    int close, changed, click, more;
    i32 mx, my, wheel;
    int key, mods, menu;
    u32 ch;
} WmEvent;

typedef struct {
    i32 w, h;
    Fb fb;
    Theme th;
    void* host;              /* estado do backend (SDL) */
} App;
void    app_init(App* a, int flags, const char* title, i32 w, i32 h);
void    app_title(App* a, const char* t);
WmEvent app_commit(App* a);  /* mostra o quadro e devolve o proximo evento (sem esperar) */
WmEvent app_peek(App* a);    /* proximo evento, sem esperar */
WmEvent app_poll(App* a);    /* proximo evento, esperando ate ~50 ms */

/* ----------------------------------------------------------- sistema */
typedef struct { u64 mem_total_kb, mem_free_kb; u32 cpus; } SysInfo;
u64  sys_time_ms(void);
u64  sys_rtc(void);
void sys_sleep(u64 ms);
void sys_yield(void);
void sys_exit(void);
i64  sys_getrandom(void* buf, u64 n);
void sys_sysinfo(SysInfo* si);
int  sys_futex_wait(volatile u32* addr, u32 val, u64 timeout_ms);   /* timeout 0 = sem limite */
int  sys_futex_wake(volatile u32* addr, int n);

/* sockets TCP nao bloqueantes. ip em ordem do host (a.b.c.d = a<<24|...) */
i64  sys_tcp_connect(u32 ip, u16 port);
i64  sys_tcp_status(i64 s);          /* 0 conectando, 1 conectado, 2 fechado/falhou, -1 invalido */
i64  sys_tcp_send(i64 s, const void* b, u64 n);   /* >0 enviados, 0 cheio, <0 erro */
i64  sys_tcp_recv(i64 s, void* b, u64 n);         /* >0 bytes, -1 fim/erro, -2 sem dados ainda */
void sys_tcp_close(i64 s);
int  host_dns_resolve(const char* name, u32* ip);

/* threads e travas */
int thread_spawn(void (*fn)(void*), void* arg, u64 stack);
extern volatile int threads_started;   /* ja ha threads alem da principal */
u32 cpu_count(void);
typedef struct { volatile long v; } Mutex;
#define MUTEX_INIT { 0 }
void mutex_lock(Mutex* m);
void mutex_unlock(Mutex* m);

/* ------------------------------------------------------------- host */
const unsigned char* host_font(int slot);          /* fontes do sistema (font.c) */
const char* host_profile_dir(void);                /* perfil do usuario */
void host_message(const char* title, const char* text);
void host_crash_handler(void);                     /* falhas vao para o log com a pilha */
#endif
