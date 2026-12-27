/* host_app.c — janela do Vela no Windows e no Linux (SDL2).
 *
 * Traduz a API de janelas do Pulsar (app_init/app_commit/app_poll e o
 * WmEvent com codigos de tecla evdev) para SDL2. O desenho e todo do motor
 * (software, num framebuffer 32 bits); o SDL so copia o quadro para a janela.
 * Sem renderizador de GPU: nenhum driver de terceiros e carregado, o que
 * mantem valida a politica "so DLLs da Microsoft" do processo endurecido. */
#include "pulsar.h"
#include <SDL.h>
#include <stdio.h>
#include <string.h>

typedef struct {
    SDL_Window* win;
    SDL_Surface* frame;        /* framebuffer do motor (XRGB8888) */
    i32 mx, my;
    WmEvent queue[256];        /* eventos sinteticos (colar, atalhos) */
    int qh, qt;
} Host;

static const Theme LIGHT = {
    0, 0xFFFFFF, 0x1C1C1E, 0x48484A, 0x8E8E93, 0x1A73E8, 0xD1D1D6, 0xE5E5EA, 0xEDEDF0, 0xF5F5F7
};

static void make_frame(App* a){
    Host* h = (Host*)a->host;
    if(h->frame) SDL_FreeSurface(h->frame);
    int w, hh;
    SDL_GetWindowSize(h->win, &w, &hh);
    if(w < 1) w = 1;
    if(hh < 1) hh = 1;
    h->frame = SDL_CreateRGBSurfaceWithFormat(0, w, hh, 32, SDL_PIXELFORMAT_RGB888);
    a->w = w; a->h = hh;
    a->fb.base = (u32*)h->frame->pixels;
    a->fb.w = w; a->fb.h = hh;
    a->fb.stride = h->frame->pitch / 4;
    a->fb.clip = rect(0, 0, w, hh);
    memset(h->frame->pixels, 0xFF, (size_t)h->frame->pitch * (size_t)hh);
}

void app_init(App* a, int flags, const char* title, i32 w, i32 h){
    (void)flags;
    memset(a, 0, sizeof *a);
    SDL_SetHint(SDL_HINT_FRAMEBUFFER_ACCELERATION, "0");
    SDL_SetHint(SDL_HINT_VIDEO_MINIMIZE_ON_FOCUS_LOSS, "0");
    if(SDL_Init(SDL_INIT_VIDEO | SDL_INIT_EVENTS) != 0){
        host_message("Vela", SDL_GetError());
        exit(1);
    }
    Host* hs = (Host*)calloc(1, sizeof *hs);
    a->host = hs;
    hs->win = SDL_CreateWindow(title, SDL_WINDOWPOS_CENTERED, SDL_WINDOWPOS_CENTERED, w < 1100 ? 1200 : w, h < 760 ? 820 : h,
                               SDL_WINDOW_RESIZABLE | SDL_WINDOW_ALLOW_HIGHDPI);
    if(!hs->win){ host_message("Vela", SDL_GetError()); exit(1); }
    SDL_SetWindowMinimumSize(hs->win, 480, 320);
    SDL_StartTextInput();
    a->th = LIGHT;
    make_frame(a);
}

void app_title(App* a, const char* t){ SDL_SetWindowTitle(((Host*)a->host)->win, t); }

static void push(Host* h, WmEvent e){
    int n = (h->qt + 1) % 256;
    if(n == h->qh) return;
    h->queue[h->qt] = e; h->qt = n;
}

static int mods_now(void){
    SDL_Keymod m = SDL_GetModState();
    return (m & KMOD_SHIFT ? MOD_SHIFT : 0) | (m & KMOD_CTRL ? MOD_CTRL : 0) | (m & KMOD_ALT ? MOD_ALT : 0);
}

static int keymap(SDL_Keycode k){
    switch(k){
    case SDLK_ESCAPE: return KEY_ESC;
    case SDLK_BACKSPACE: return KEY_BACKSPACE;
    case SDLK_TAB: return KEY_TAB;
    case SDLK_RETURN: return KEY_ENTER;
    case SDLK_KP_ENTER: return KEY_KPENTER;
    case SDLK_HOME: return KEY_HOME;
    case SDLK_END: return KEY_END;
    case SDLK_UP: return KEY_UP;
    case SDLK_DOWN: return KEY_DOWN;
    case SDLK_LEFT: return KEY_LEFT;
    case SDLK_RIGHT: return KEY_RIGHT;
    case SDLK_PAGEUP: return KEY_PGUP;
    case SDLK_PAGEDOWN: return KEY_PGDN;
    case SDLK_DELETE: return KEY_DELETE;
    }
    return 0;
}

/* texto UTF-8 -> um evento por caractere */
static void push_text(Host* h, const char* s){
    const u8* p = (const u8*)s;
    while(*p){
        u32 cp; int n;
        if(*p < 0x80){ cp = *p; n = 1; }
        else if((*p & 0xE0) == 0xC0){ cp = *p & 0x1F; n = 2; }
        else if((*p & 0xF0) == 0xE0){ cp = *p & 0x0F; n = 3; }
        else { cp = *p & 0x07; n = 4; }
        for(int i = 1; i < n; i++){ if(!p[i]) return; cp = (cp << 6) | (p[i] & 0x3F); }
        p += n;
        if(cp == '\n' || cp == '\r' || cp == '\t') continue;
        WmEvent e; memset(&e, 0, sizeof e);
        e.key = cp == ' ' ? KEY_SPACE : KEY_A; e.ch = cp; e.mods = 0;
        e.mx = h->mx; e.my = h->my;
        push(h, e);
    }
}

/* um evento SDL -> WmEvent (0 se nao interessa ao motor) */
static FILE* dbg_file(void);
static int translate(App* a, SDL_Event* s, WmEvent* e){
    Host* h = (Host*)a->host;
    memset(e, 0, sizeof *e);
    switch(s->type){
    case SDL_QUIT: e->close = 1; break;
    case SDL_WINDOWEVENT:
        if(s->window.event == SDL_WINDOWEVENT_SIZE_CHANGED || s->window.event == SDL_WINDOWEVENT_RESIZED){ make_frame(a); e->changed = 1; }
        else if(s->window.event == SDL_WINDOWEVENT_EXPOSED || s->window.event == SDL_WINDOWEVENT_RESTORED) e->changed = 1;
        else return 0;
        break;
    case SDL_MOUSEMOTION: h->mx = s->motion.x; h->my = s->motion.y; break;
    case SDL_MOUSEBUTTONDOWN:
        h->mx = s->button.x; h->my = s->button.y;
        if(s->button.button == SDL_BUTTON_LEFT) e->click = 1;
        else if(s->button.button == SDL_BUTTON_MIDDLE){ e->click = 1; e->mods = MOD_CTRL; }       /* meio = Ctrl+clique (aba nova / fechar aba) */
        else if(s->button.button == SDL_BUTTON_X1){ e->key = KEY_BACKSPACE; e->mods = MOD_ALT; }   /* botao "voltar" do mouse */
        else return 0;
        break;
    case SDL_MOUSEWHEEL: e->wheel = s->wheel.y; break;
    case SDL_TEXTINPUT: push_text(h, s->text.text); return 0;
    case SDL_KEYDOWN: {
        int m = mods_now();
        SDL_Keycode k = s->key.keysym.sym;
        if(k == SDLK_F5 || ((m & MOD_CTRL) && k == SDLK_r)){ e->menu = APP_MENU_RELOAD; break; }
        if(k == SDLK_F6){ e->key = KEY_L; e->mods = MOD_CTRL; break; }                    /* foca a barra de endereco */
        if((m & MOD_CTRL) && k == SDLK_v){
            char* t = SDL_GetClipboardText();
            if(t){ push_text(h, t); SDL_free(t); }
            return 0;
        }
        if((m & MOD_ALT) && k == SDLK_LEFT){ e->key = KEY_BACKSPACE; e->mods = MOD_ALT; break; }
        if((m & MOD_ALT) && k == SDLK_HOME){ e->menu = APP_MENU_CLEAR; break; }
        int key = keymap(k);
        if(!key && (m & MOD_CTRL)){
            /* atalhos Ctrl+letra/numero: codigo evdev (no Pulsar ja chega assim) */
            static const u8 LET[26] = { 30,48,46,32,18,33,34,35,23,36,37,38,50,49,24,25,16,19,31,20,22,47,17,45,21,44 };
            if(k >= SDLK_a && k <= SDLK_z) key = LET[k - SDLK_a];
            else if(k >= SDLK_1 && k <= SDLK_9) key = KEY_1 + (int)(k - SDLK_1);
            else if(k == SDLK_0) key = KEY_0;
        }
        if(!key) return 0;                       /* letras chegam por SDL_TEXTINPUT */
        e->key = key; e->mods = m;
        break;
    }
    default: return 0;
    }
    e->mx = h->mx; e->my = h->my;
    return 1;
}

/* VELA_DEBUG_EVENTOS=arquivo: registra os eventos entregues ao motor */
static FILE* dbg_file(void){
    static int init = 0; static FILE* f = NULL;
    if(!init){ init = 1; const char* p = getenv("VELA_DEBUG_EVENTOS"); if(p && *p) f = fopen(p, "w"); }
    return f;
}

static WmEvent next_event(App* a, int wait_ms){
    Host* h = (Host*)a->host;
    WmEvent e; memset(&e, 0, sizeof e);
    for(;;){
        if(h->qh != h->qt){ e = h->queue[h->qh]; h->qh = (h->qh + 1) % 256; break; }
        SDL_Event s;
        int got = wait_ms > 0 ? SDL_WaitEventTimeout(&s, wait_ms) : SDL_PollEvent(&s);
        if(!got){ e.mx = h->mx; e.my = h->my; break; }
        /* tudo pela mesma fila, na ordem em que chegou: o texto digitado
         * (SDL_TEXTINPUT, enfileirado por caractere) nao pode ser passado
         * para tras por um Enter que veio depois dele */
        WmEvent t;
        if(translate(a, &s, &t)) push(h, t);
        wait_ms = 0;                             /* ja acordou: o resto sem esperar */
    }
    e.more = h->qh != h->qt || SDL_PeepEvents(NULL, 0, SDL_PEEKEVENT, SDL_FIRSTEVENT, SDL_LASTEVENT) > 0;
    FILE* df = dbg_file();
    if(df && (e.key || e.click || e.close || e.menu || e.wheel)){
        fprintf(df, "key=%d ch=%u mods=%d click=%d menu=%d wheel=%d at %d,%d more=%d\n", e.key, e.ch, e.mods, e.click, e.menu, e.wheel, e.mx, e.my, e.more);
        fflush(df);
    }
    return e;
}

WmEvent app_commit(App* a){
    Host* h = (Host*)a->host;
    SDL_Surface* ws = SDL_GetWindowSurface(h->win);
    if(ws){
        SDL_BlitSurface(h->frame, NULL, ws, NULL);
        SDL_UpdateWindowSurface(h->win);
    }
    return next_event(a, 0);
}
WmEvent app_peek(App* a){ return next_event(a, 0); }
WmEvent app_poll(App* a){ return next_event(a, 50); }

/* ------------------------------------------------- captura (testes) */
int host_save_bmp(App* a, const char* path){ return SDL_SaveBMP(((Host*)a->host)->frame, path); }
