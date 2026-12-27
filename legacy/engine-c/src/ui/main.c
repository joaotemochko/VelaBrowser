/* main.c — Vela, o navegador do Pulsar OS (C).
 *
 * Interface (barra de endereco, rolagem), o laco de eventos e a sequencia
 * de carga de uma pagina:
 *   HTTP(S) -> parser HTML -> folhas de estilo (todas em paralelo) ->
 *   primeira pintura -> scripts (pre-baixados em paralelo, executados um
 *   por volta do laco, sem travar a interface) -> DOMContentLoaded/load.
 *   Imagens chegam em lotes paralelos no tempo ocioso; timers no laco.
 * Toda navegacao pedida durante um script (location.href = ...) e adiada
 * para o laco, pois o runtime do JS e destruido ao trocar de pagina. */
#include "vela.h"
#include <time.h>
#if defined(VELA_HOST) && defined(_WIN32)
#include <windows.h>
#endif

#define TABBAR 38                        /* barra de abas */
#define TOP (TABBAR + 56)
#define SCROLLBAR 10
#define HIST 32
#define MAX_SHEETS 128                    /* folhas por pagina (portais passam de 40) */
#define MAX_SCRIPTS 1024                  /* scripts externos por pagina (o Reddit carrega centenas de modulos) */
#define MAX_RUN 4096                      /* scripts executados por pagina, inclusive inline */

static App app;
#ifdef VELA_HOST
static const char* host_start_url = NULL;
static const char* host_shot = NULL;          /* --captura: salva a tela e sai */
static u64 host_shot_wait = 25000;
static i32 host_scroll = 0;                    /* --rolar: rola antes da captura */
static int host_private = 0;
int host_save_bmp(App* a, const char* path);
static void host_console(void){
#ifdef _WIN32
    if(!AttachConsole((unsigned long)-1)) AllocConsole();
    freopen("CONOUT$", "w", stdout); freopen("CONOUT$", "w", stderr);
#endif
}
#endif
static DList dl;
static char addr[URLMAX] = "";          /* texto da barra de endereco */
static int addr_n = 0, addr_cur = 0, editing = 0, addr_all = 0;   /* addr_all: tudo selecionado */
static char shown[URLMAX] = "";         /* URL da pagina exibida */
static char hist[HIST][URLMAX];
static int nhist = 0;
i32 view_w = 800, view_h = 600, scroll_y = 0;
static int need_layout = 0;
static u64 last_tick = 0, last_layout = 0, layout_cost = 0;
static int loading = 0;                 /* pagina ainda chegando (linha sob a barra) */
static int page_dirty = 1;              /* o conteudo precisa ser repintado */
static char bubble[URLMAX];             /* balao no canto: link sob o mouse ou aviso */
static Rect bubble_r;                   /* onde o balao foi desenhado (para apagar) */
static char notice[256];                /* aviso temporario (alert(), endereco invalido) */
static u64 notice_until = 0;

/* navegacao pendente (pedida por clique, formulario ou JS) */
/* newtab: 0 mesma aba, 1 aba nova na frente, 2 aba nova em segundo plano */
typedef struct { int on; char url[URLMAX]; char method[8]; char* body; int blen; char ctype[96]; int newtab; } Pend;
static Pend pend;

static void draw(i32 mx, i32 my);
static void draw_tabs(Fb* fb, const Theme* th, i32 mx, i32 my);
static void relayout(void);
static int sync_styles(void);

/* ------------------------------------------------------- utilidades da UI */
void vela_status(const char* m){
    snprintf(notice, sizeof notice, "%s", m);
    notice_until = sys_time_ms() + 5000;
}
const char* vela_url(void){ return shown[0] ? shown : "about:blank"; }
void vela_set_url(const char* u){
    snprintf(shown, sizeof shown, "%s", u);
    if(!editing){ snprintf(addr, sizeof addr, "%s", shown); addr_n = addr_cur = (int)strlen(addr); }
}
/* ------------------------------------------------ historico de navegacao
 * Gravado cifrado no perfil (vela_profile_save: chave presa ao TPM/DPAPI
 * deste PC e usuario). Levado para outro PC, nao abre: o Vela de la bloqueia
 * o perfil e comeca um novo. No Pulsar (sem perfil em disco) fica so na sessao. */
#define HLOG 500
static struct { u64 t; char* url; char* title; } hlog[HLOG];
static int nhlog = 0;
static int core_status = 0;                 /* VELA_INIT_* */

static void hlog_save(void){
    Buf b = {0};
    for(int i = 0; i < nhlog; i++) buf_printf(&b, "%llu\t%s\t%s\n", (unsigned long long)hlog[i].t, hlog[i].url, hlog[i].title ? hlog[i].title : "");
    vela_profile_save("historico", (const unsigned char*)(b.p ? b.p : ""), (size_t)b.n);
    if(b.p) memset(b.p, 0, (size_t)b.cap);
    buf_free(&b);
}
static void hlog_load(void){
    size_t n = 0;
    unsigned char* d = vela_profile_load("historico", &n);
    if(!d) return;
    char* s = (char*)malloc(n + 1); memcpy(s, d, n); s[n] = 0;
    vela_buffer_free(d, n);
    for(char* line = strtok(s, "\n"); line && nhlog < HLOG; line = strtok(NULL, "\n")){
        char* a = strchr(line, '\t'); if(!a) continue; *a++ = 0;
        char* b = strchr(a, '\t'); if(b) *b++ = 0;
        hlog[nhlog].t = strtoull(line, NULL, 10);
        hlog[nhlog].url = strdup(a); hlog[nhlog].title = b && *b ? strdup(b) : NULL;
        nhlog++;
    }
    memset(s, 0, n); free(s);
}
static void hlog_add(const char* url){
    if(!str_istarts(url, "http://") && !str_istarts(url, "https://")) return;
    if(nhlog && !strcmp(hlog[nhlog - 1].url, url)) return;
    if(nhlog == HLOG){ free(hlog[0].url); free(hlog[0].title); memmove(hlog, hlog + 1, sizeof(hlog[0]) * (HLOG - 1)); nhlog--; }
    hlog[nhlog].t = sys_rtc(); hlog[nhlog].url = strdup(url); hlog[nhlog].title = NULL;
    nhlog++;
    hlog_save();
}
static void hlog_clear(void){
    for(int i = 0; i < nhlog; i++){ free(hlog[i].url); free(hlog[i].title); }
    nhlog = 0;
    hlog_save();
}

static void tab_title_changed(void);
void vela_title_changed(void){
    tab_title_changed();
    char t[160];
    if(doc && doc->title[0]) snprintf(t, sizeof t, "%s - Vela", doc->title); else snprintf(t, sizeof t, "Vela");
    app_title(&app, t);
    if(doc && doc->title[0] && nhlog && !strcmp(hlog[nhlog - 1].url, shown) && !hlog[nhlog - 1].title){
        hlog[nhlog - 1].title = strdup(doc->title);
        hlog_save();
    }
}
void vela_scroll_to(i32 y){
    i32 maxs = dl.height - view_h; if(maxs < 0) maxs = 0;
    i32 ny = y < 0 ? 0 : y > maxs ? maxs : y;
    if(ny != scroll_y){ scroll_y = ny; page_dirty = 1; }
}
Node* vela_hit(i32 x, i32 y){ return doc ? layout_hit(&dl, x, y, scroll_y) : NULL; }

void vela_navigate(const char* url, const char* method, const char* body, int blen, const char* ctype){
    pend.on = 1;
    snprintf(pend.url, sizeof pend.url, "%s", url);
    snprintf(pend.method, sizeof pend.method, "%s", method ? method : "GET");
    free(pend.body); pend.body = NULL; pend.blen = 0;
    if(body){ pend.body = (char*)malloc((size_t)blen + 1); memcpy(pend.body, body, (size_t)blen); pend.body[blen] = 0; pend.blen = blen; }
    snprintf(pend.ctype, sizeof pend.ctype, "%s", ctype ? ctype : "");
    pend.newtab = 0;
}
/* abre `url` numa aba nova (adiado para o laco: nunca troca de aba durante um script) */
void vela_open_tab(const char* url, int background){
    vela_navigate(url, NULL, NULL, 0, NULL);
    pend.newtab = background ? 2 : 1;
}

/* --------------------------------------------------------------- layout */
static void scan_images(void){
    for(Node* n = doc->root; n; n = dom_next_in_tree(n, doc->root)){
        if(n->type != N_ELEM || n->img || !n->cs) continue;
        if(dom_is(n, "svg")){
            /* SVG inline: serializa e rasteriza (cor atual para currentColor) */
            Buf b = {0}; svg_serialize(n, &b);
            char key[64]; snprintf(key, sizeof key, "svg:%p:%d:%06x", (void*)doc, n->id, n->cs->color & 0xFFFFFF);
            if(b.n) n->img = image_svg_inline(key, b.p, b.n, n->cs->color);
            buf_free(&b);
            continue;
        }
        int is_img = dom_is(n, "img") || (dom_is(n, "input") && dom_attr(n, "type") && str_ieq(dom_attr(n, "type"), "image"));
        if(!is_img) continue;
        const char* src = dom_attr(n, "src");
        if(!src || !*src || str_istarts(src, "data:")) src = dom_attr(n, "data-src");
        if(!src || !*src){
            /* srcset: primeira candidata */
            const char* ss = dom_attr(n, "srcset");
            if(!ss) ss = dom_attr(n, "data-srcset");
            static char first[URLMAX];
            if(ss){ int k = 0; while(*ss == ' ') ss++; while(ss[k] && ss[k] != ' ' && ss[k] != ',' && k < URLMAX - 1){ first[k] = ss[k]; k++; } first[k] = 0; src = first; }
        }
        if(!src || !*src) continue;
        char u[URLMAX];
        if(url_resolve(doc->url, src, u, sizeof u)) n->img = image_get(u);
    }
}

/* o estilo so e refeito quando algo que o afeta mudou: DOM, folhas, foco,
 * tamanho da janela. Imagens e fontes que chegam so refazem o layout. */
static Doc* styled_doc = NULL;
static i32 styled_w = -1, styled_h = -1;
static void relayout(void){
    if(!doc) return;
    arena_reset(&frame_arena);
    view_w = app.w - SCROLLBAR; view_h = app.h - TOP;
    u64 t0 = sys_time_ms();
    int sheets_changed = sync_styles();
    u64 t1 = sys_time_ms();
    if(sheets_changed || doc->dirty || styled_doc != doc || styled_w != view_w || styled_h != view_h){
        for(int i = 0; i < doc->nnodes; i++) doc->byid[i]->cs = NULL;
        css_style_doc(doc, view_w, view_h);
        styled_doc = doc; styled_w = view_w; styled_h = view_h;
    }
    u64 t2 = sys_time_ms();
    scan_images();
    layout_doc(doc, &dl, view_w, view_h);
    u64 t3 = sys_time_ms();
    if(t3 - t0 > 50) printf("[vela] relayout: folhas %u ms, estilo %u ms, layout %u ms (%d nodos, %d itens)\n",
        (unsigned)(t1 - t0), (unsigned)(t2 - t1), (unsigned)(t3 - t2), doc->nnodes, dl.n);
    doc->dirty = 0;
    need_layout = 0;
    last_layout = t3;
    layout_cost = t3 - t0;
    page_dirty = 1;
    vela_scroll_to(scroll_y);
}

/* --------------------------------------------------------------- pagina */
static int media_ok(Node* n){
    const char* m = dom_attr(n, "media");
    return !m || css_media_ok(m, (int)strlen(m));
}
/* 1 = classico, 2 = modulo, 0 = nao e JS (JSON, templates...) */
static int js_kind(Node* s){
    const char* t = dom_attr(s, "type");
    if(!t || !*t) return 1;
    if(str_ieq(t, "module")) return 2;
    return str_ieq(t, "text/javascript") || str_ieq(t, "application/javascript") || str_ieq(t, "application/x-javascript")
        || str_ieq(t, "text/ecmascript") || str_ieq(t, "application/ecmascript") || str_ieq(t, "text/jscript");
}

/* ---- folhas de estilo: cada <link> e pedido a thread de rede e analisado
 * num worker assim que chega; aqui so se juntam as prontas, na ordem do
 * documento. `page_gen` muda quando uma pagina nova assume: entregas
 * atrasadas da pagina anterior sao descartadas. */
static u32 page_gen = 1, page_gen_counter = 1;
typedef struct { char url[URLMAX]; Sheet* sheet; Arena* arena; int state; } SheetEntry;   /* 0 chegando, 1 ok, 2 falhou */
static SheetEntry sheet_cache[MAX_SHEETS];
static int nsheet_cache = 0, css_pending = 0;
typedef struct { Req rq; int idx; u32 gen; Arena* arena; Sheet* sheet; } CssReq;

static void css_run(Task* t){                      /* worker */
    CssReq* q = (CssReq*)t;
    Resp* r = &q->rq.f.r;
    if(r->status == 200 && r->len < 4 * 1024 * 1024){
        q->arena = (Arena*)calloc(1, sizeof(Arena));
        q->sheet = css_parse_sheet(q->arena, r->body, r->len, 1);
        css_sheet_set_base(q->sheet, q->arena, r->url);
    }
    resp_free(r);
}
static void css_done(Task* t){                     /* principal */
    CssReq* q = (CssReq*)t;
    if(q->gen == page_gen && q->idx < nsheet_cache){
        SheetEntry* e = &sheet_cache[q->idx];
        e->sheet = q->sheet; e->arena = q->arena; e->state = q->sheet ? 1 : 2;
        css_pending--;
        if(doc) doc->dirty = 1;
    } else if(q->arena){ arena_reset(q->arena); free(q->arena); }
    req_free(&q->rq);
}

static void sheets_reset(void){
    for(int i = 0; i < nsheet_cache; i++) if(sheet_cache[i].arena){ arena_reset(sheet_cache[i].arena); free(sheet_cache[i].arena); }
    nsheet_cache = 0; css_pending = 0;
}

static int link_sheet_url(Node* x, char* u){
    if(!dom_is(x, "link")) return 0;
    const char* rel = dom_attr(x, "rel"); const char* href = dom_attr(x, "href");
    if(!rel || !href || !str_icontains(rel, "stylesheet") || str_icontains(rel, "alternate") || !media_ok(x) || dom_attr(x, "disabled")) return 0;
    return url_resolve(doc->url, href, u, URLMAX);
}

/* pede as folhas novas (sem esperar) */
static void request_styles(void){
    for(Node* x = doc->root; x; x = dom_next_in_tree(x, doc->root)){
        if(x->type != N_ELEM || (x->flags & NF_SHEET_TRIED) || !dom_is(x, "link")) continue;
        char u[URLMAX];
        if(!link_sheet_url(x, u)) continue;
        x->flags |= NF_SHEET_TRIED;
        int known = 0;
        for(int i = 0; i < nsheet_cache; i++) if(!strcmp(sheet_cache[i].url, u)) known = 1;
        if(known || nsheet_cache >= MAX_SHEETS) continue;
        SheetEntry* e = &sheet_cache[nsheet_cache];
        memset(e, 0, sizeof *e);
        snprintf(e->url, URLMAX, "%s", u);
        CssReq* q = (CssReq*)calloc(1, sizeof *q);
        Req* r = req_new(u, 0); q->rq = *r; free(r); q->rq.f.url = q->rq.url;
        q->rq.rtype = VELA_RT_STYLESHEET;
        q->rq.task.run = css_run; q->rq.task.done = css_done;
        q->idx = nsheet_cache; q->gen = page_gen;
        nsheet_cache++; css_pending++;
        net_submit(&q->rq);
    }
}

static int sync_styles(void){
    request_styles();
    Sheet* list[256]; int n = 0;
    for(Node* x = doc->root; x && n < 256; x = dom_next_in_tree(x, doc->root)){
        if(x->type != N_ELEM) continue;
        if(dom_is(x, "style")){
            if(!media_ok(x)) continue;
            Buf b = {0}; dom_text_content(x, &b);
            u32 h = hash_str(b.p ? b.p : "", b.n) | 1;
            if(!x->sheet || x->sheet_hash != h){ x->sheet = css_parse_sheet(&doc->arena, b.p ? b.p : "", b.n, 1); x->sheet_hash = h; css_sheet_set_base(x->sheet, &doc->arena, doc->url); }
            buf_free(&b);
            list[n++] = x->sheet;
        } else if(dom_is(x, "link")){
            char u[URLMAX];
            if(!link_sheet_url(x, u)) continue;
            Sheet* sh = NULL;
            for(int i = 0; i < nsheet_cache; i++) if(sheet_cache[i].state == 1 && !strcmp(sheet_cache[i].url, u)){ sh = sheet_cache[i].sheet; break; }
            int dup = 0;
            for(int i = 0; i < n; i++) if(list[i] == sh) dup = 1;
            if(sh && !dup) list[n++] = sh;
        }
    }
    return css_set_sheets(doc, list, n);
}

/* ---- scripts: todos pedidos de uma vez quando o HTML chega; executados na
 * ordem do documento, um por volta do laco, conforme ficam prontos */
typedef struct { Req rq; int ready, orphan; } ScriptReq;
typedef struct { int active, loaded, count; Node* cur; ScriptReq* pre[MAX_SCRIPTS]; int npre; } ScState;
static ScState sc;

static void script_done(Task* t){
    ScriptReq* q = (ScriptReq*)t;
    if(q->orphan) req_free(&q->rq); else q->ready = 1;
}
static void scripts_free(void){
    for(int i = 0; i < sc.npre; i++){
        if(sc.pre[i]->ready) req_free(&sc.pre[i]->rq);
        else sc.pre[i]->orphan = 1;                 /* ainda em voo: libera na entrega */
    }
    memset(&sc, 0, sizeof sc);
}

static int script_url(Node* s, char* u){
    const char* src = dom_attr(s, "src");
    const char* t = dom_attr(s, "type");
    if(!src || !*src || !js_kind(s) || (t && str_ieq(t, "importmap"))) return 0;
    if(js_kind(s) == 1 && dom_attr(s, "nomodule")) return 0;
    return url_resolve(doc->url, src, u, URLMAX);
}

static ScriptReq* script_request(const char* u){
    for(int i = 0; i < sc.npre; i++) if(!strcmp(sc.pre[i]->rq.url, u)) return sc.pre[i];
    if(sc.npre >= MAX_SCRIPTS) return NULL;
    ScriptReq* q = (ScriptReq*)calloc(1, sizeof *q);
    Req* r = req_new(u, 0); q->rq = *r; free(r); q->rq.f.url = q->rq.url;
    q->rq.rtype = VELA_RT_SCRIPT;
    q->rq.task.done = script_done;
    sc.pre[sc.npre++] = q;
    net_submit(&q->rq);
    return q;
}

static void scripts_prefetch(void){
    for(Node* x = doc->root; x; x = dom_next_in_tree(x, doc->root)){
        if(!dom_is(x, "script") || (x->flags & NF_SCRIPT_DONE)) continue;
        char u[URLMAX];
        if(script_url(x, u)) script_request(u);
    }
}

/* 0 = o script ainda esta chegando (tente depois) */
static int run_one_script(Node* s, int idx){
    const char* t = dom_attr(s, "type");
    if(t && str_ieq(t, "importmap")){
        s->flags |= NF_SCRIPT_DONE;
        Buf b = {0}; dom_text_content(s, &b);
        if(b.n) js_set_importmap(buf_cstr(&b));
        buf_free(&b);
        return 1;
    }
    int kind = js_kind(s);
    if(!kind || (kind == 1 && dom_attr(s, "nomodule"))){ s->flags |= NF_SCRIPT_DONE; return 1; }
    const char* src = dom_attr(s, "src");
    if(src && str_istarts(src, "data:")){
        /* <script src="data:..."> roda como inline */
        s->flags |= NF_SCRIPT_DONE;
        Buf b = {0};
        if(js_data_url(src, &b)){
            if(kind == 2) js_run_module(b.p ? b.p : "", b.n, src, s); else js_run_script(b.p ? b.p : "", b.n, "data:", s);
            js_fire(s, "load");
        } else js_fire(s, "error");
        buf_free(&b);
        return 1;
    }
    if(src && *src){
        char u[URLMAX];
        if(!script_url(s, u)){ s->flags |= NF_SCRIPT_DONE; return 1; }
        ScriptReq* q = script_request(u);
        if(q && !q->ready) return 0;
        s->flags |= NF_SCRIPT_DONE;
        Resp* r = q ? &q->rq.f.r : NULL;
        if(q && q->rq.f.ok && r->status == 200){
            u64 t0 = sys_time_ms();
            if(kind == 2) js_run_module(r->body, r->len, r->url, s);
            else js_run_script(r->body, r->len, u, s);
            printf("[vela] script %s: %u ms\n", u, (unsigned)(sys_time_ms() - t0));
            js_fire(s, "load");
        } else {
            printf("[vela] script falhou: %s (%s, HTTP %d, %s)\n", u, q ? "baixado" : "sem vaga", r ? r->status : 0, r && r->err[0] ? r->err : "-");
            js_fire(s, "error");
        }
        return 1;
    }
    s->flags |= NF_SCRIPT_DONE;
    Buf b = {0}; dom_text_content(s, &b);
    if(b.n){
        if(kind == 2){ char name[URLMAX + 16]; snprintf(name, sizeof name, "%s#modulo-%d", vela_url(), idx); js_run_module(b.p, b.n, name, s); }
        else js_run_script(b.p, b.n, "inline", s);
    }
    buf_free(&b);
    return 1;
}

static void meta_refresh(void){
    for(Node* n = doc->root; n && !pend.on; n = dom_next_in_tree(n, doc->root)){
        if(!dom_is(n, "meta")) continue;
        const char* he = dom_attr(n, "http-equiv"); const char* c = dom_attr(n, "content");
        if(!he || !c || !str_ieq(he, "refresh") || atoi(c) > 5) continue;
        const char* u = str_icontains(c, "url=");
        if(u){ u += 4; while(*u == '\'' || *u == '"' || *u == ' ') u++; char t[URLMAX]; snprintf(t, sizeof t, "%s", u);
            int l = (int)strlen(t); while(l && (t[l - 1] == '\'' || t[l - 1] == '"')) t[--l] = 0;
            char out[URLMAX]; if(url_resolve(doc->url, t, out, sizeof out)) vela_navigate(out, NULL, NULL, 0, NULL); }
    }
}

static Node* queued_script = NULL;                 /* inserido pelo JS, esperando chegar */

/* executa o proximo script pronto; 0 quando a fase de scripts acabou */
static int script_step(void){
    if(!sc.active || !doc || pend.on) return 0;
    while(sc.cur && !(dom_is(sc.cur, "script") && !(sc.cur->flags & NF_SCRIPT_DONE))) sc.cur = dom_next_in_tree(sc.cur, doc->root);
    if(sc.cur && sc.count < MAX_RUN){
        Node* n = sc.cur;
        if(!run_one_script(n, sc.count + 1)) return 1;     /* ainda chegando */
        sc.count++;
        int ok = 0; for(Node* a = n; a; a = a->parent) if(a == doc->root){ ok = 1; break; }
        sc.cur = ok ? dom_next_in_tree(n, doc->root) : doc->root;    /* removido: recomeca */
        return 1;
    }
    if(!queued_script) queued_script = js_next_script();          /* inseridos pelo JS */
    if(queued_script){
        if(run_one_script(queued_script, sc.count + 1)){ queued_script = NULL; sc.count++; }
        return 1;
    }
    if(!sc.loaded){
        sc.loaded = 1;
        js_fire_loaded();
        vela_title_changed();
        meta_refresh();
        return 1;
    }
    sc.active = 0;
    return 0;
}

/* scripts inseridos depois da carga (timers, cliques) */
static void run_queued_scripts(void){
    if(sc.active) return;
    if(!queued_script) queued_script = js_next_script();
    if(queued_script && run_one_script(queued_script, ++sc.count)) queued_script = NULL;
}

/* pede todas as <img> ja no HTML (as imagens sao decodificadas por workers) */
static void request_images(void){
    for(Node* n = doc->root; n; n = dom_next_in_tree(n, doc->root)){
        if(!dom_is(n, "img") || n->img) continue;
        const char* src = dom_attr(n, "src");
        if(!src || !*src || str_istarts(src, "data:")) src = dom_attr(n, "data-src");
        if(!src || !*src) continue;
        char u[URLMAX];
        if(url_resolve(doc->url, src, u, sizeof u)) n->img = image_get(u);
    }
}

static void error_page(const char* url, const char* msg){
    Buf b = {0};
    buf_puts(&b, "<html><head><title>Erro</title></head><body style=\"font-family:sans-serif;margin:0;background:#f6f6f8\">"
                 "<div style=\"max-width:640px;margin:60px auto;padding:28px 32px;background:white;border:1px solid #e2e2e7;border-radius:12px\">"
                 "<h1 style=\"font-size:26px;color:#d93025;margin:0 0 12px\">Não foi possível abrir a página</h1><p style=\"color:#333;font-size:16px\">");
    for(const char* p = msg; *p; p++){ if(*p == '<') buf_puts(&b, "&lt;"); else if(*p == '&') buf_puts(&b, "&amp;"); else buf_putc(&b, *p); }
    buf_puts(&b, "</p><p style=\"color:#888;font-size:13px;word-break:break-all\">");
    for(const char* p = url; *p; p++){ if(*p == '<') buf_puts(&b, "&lt;"); else if(*p == '&') buf_puts(&b, "&amp;"); else buf_putc(&b, *p); }
    buf_puts(&b, "</p></div></body></html>");
    doc = html_parse(b.p, b.n, url);
    buf_free(&b);
}

static void scroll_to_fragment(const char* frag){
    if(!doc || !frag || !*frag) return;
    Node* t = dom_by_id(doc->root, frag);
    if(!t){
        for(Node* n = doc->root; n; n = dom_next_in_tree(n, doc->root))
            if(dom_is(n, "a") && dom_attr(n, "name") && !strcmp(dom_attr(n, "name"), frag)){ t = n; break; }
    }
    if(t && t->cs) vela_scroll_to(t->by);
}

static int charset_latin1(const char* ctype, const char* body, int len){
    const char* cs = str_icontains(ctype, "charset=");
    char buf[2048]; int n = len < 2047 ? len : 2047;
    if(!cs){ memcpy(buf, body, (size_t)n); buf[n] = 0; cs = str_icontains(buf, "charset="); if(cs) cs += 8; } else cs += 8;
    if(!cs) return 0;
    while(*cs == '"' || *cs == '\'' || *cs == ' ') cs++;
    return str_istarts(cs, "iso-8859") || str_istarts(cs, "windows-125") || str_istarts(cs, "latin1") || str_istarts(cs, "us-ascii");
}

static const char* START_PAGE = "about:vela";

/* ---- navegacao assincrona: o HTML e pedido a thread de rede e a pagina
 * atual continua na tela (e respondendo) ate ele chegar */
typedef struct { Req rq; u32 nav; int push; char* body; } PageReq;
static u32 nav_seq = 0, nav_counter = 0;   /* a navegacao mais recente (desta aba) */
static PageReq* page_req = NULL;        /* HTML a caminho */
static int waiting_css = 0;             /* pagina nova esperando as folhas para pintar */
static u64 css_wait_since = 0, nav_t0 = 0;

static void page_teardown(void){
    scripts_free();
    queued_script = NULL;
    js_stop();
    if(doc){ doc_free(doc); doc = NULL; }
    styled_doc = NULL;                    /* (um Doc novo pode ter o mesmo endereco) */
    css_forget_doc();
    sheets_reset();
    image_reset();
    arena_reset(&frame_arena);
    dl.n = 0; dl.height = 0;
    scroll_y = 0;
    page_dirty = 1;
    js_status[0] = 0;
    waiting_css = 0;
    page_gen = ++page_gen_counter;
}

/* primeira pintura: folhas prontas (ou demorando demais) */
static i32 pending_scroll = -1;              /* aba recarregada: rolagem a restaurar */
static void first_paint(void){
    waiting_css = 0;
    relayout();
    const char* h = strchr(shown, '#');
    scroll_to_fragment(h ? h + 1 : NULL);
    if(pending_scroll >= 0){ vela_scroll_to(pending_scroll); pending_scroll = -1; }
    printf("[vela] primeira pintura de %s em %u ms\n", shown, (unsigned)(sys_time_ms() - nav_t0));
    if(js_enabled()){ sc.active = 1; sc.cur = doc->root; }
}

/* <img>: dispara load/error quando a imagem termina (sites mostram a foto
 * so depois do onload: fade-in, carregadores proprios) */
static u32 img_events_seen = 0;
static void image_events(void){
    u32 f = image_finished();
    if(f == img_events_seen || !doc || !js_enabled()) return;
    img_events_seen = f;
    for(Node* n = doc->root; n; n = dom_next_in_tree(n, doc->root)){
        if(n->type != N_ELEM || !n->img || (n->flags & NF_IMG_EVENT) || n->img->state == 0) continue;
        n->flags |= NF_IMG_EVENT;
        js_fire(n, n->img->state == 1 ? "load" : "error");
    }
}

static int tab_park(PageReq* q);
static void html_done(Task* t){
    PageReq* q = (PageReq*)t;
    if(q != page_req || q->nav != nav_seq){
        if(tab_park(q)) return;                     /* era de uma aba em segundo plano */
        free(q->body); req_free(&q->rq); return;    /* superada */
    }
    page_req = NULL;
    Resp* r = &q->rq.f.r;
    page_teardown();
    if(!q->rq.f.ok){
        vela_set_url(q->rq.url);
        error_page(q->rq.url, r->err);
        relayout(); vela_title_changed();
        free(q->body); req_free(&q->rq);
        return;
    }
    const char* hash = strchr(q->rq.url, '#');
    char final[URLMAX];
    snprintf(final, sizeof final, "%s%s", r->url, hash ? hash : "");
    vela_set_url(final);
    hlog_add(final);
    int is_html = str_icontains(r->ctype, "html") || (!r->ctype[0] && r->len && memchr(r->body, '<', (size_t)(r->len < 512 ? r->len : 512)));
    if(!is_html){
        Buf b = {0};
        if(str_istarts(r->ctype, "image/")){
            buf_puts(&b, "<html><body style=\"margin:0;background:#202124;text-align:center\"><img style=\"max-width:100%\" src=\"");
            buf_puts(&b, r->url); buf_puts(&b, "\"></body></html>");
        } else if(str_istarts(r->ctype, "text/") || str_icontains(r->ctype, "json") || str_icontains(r->ctype, "javascript") || str_icontains(r->ctype, "xml")){
            buf_puts(&b, "<html><body><pre style=\"white-space:pre-wrap;font-size:14px\">");
            for(int i = 0; i < r->len; i++){ char c = r->body[i]; if(c == '<') buf_puts(&b, "&lt;"); else if(c == '&') buf_puts(&b, "&amp;"); else buf_putc(&b, c); }
            buf_puts(&b, "</pre></body></html>");
        } else {
            char m[300]; snprintf(m, sizeof m, "O Vela não sabe exibir este tipo de arquivo (%s).", r->ctype[0] ? r->ctype : "desconhecido");
            error_page(r->url, m);
            relayout(); vela_title_changed();
            free(q->body); req_free(&q->rq); buf_free(&b);
            return;
        }
        doc = html_parse(b.p, b.n, r->url);
        buf_free(&b);
    } else if(charset_latin1(r->ctype, r->body, r->len)){
        int n; char* u = utf8_from_latin1(r->body, r->len, &n);
        doc = html_parse(u, n, r->url);
        free(u);
    } else doc = html_parse(r->body, r->len, r->url);
    free(q->body); req_free(&q->rq);
    vela_title_changed();
    /* tudo de uma vez: folhas, scripts e imagens comecam a chegar em paralelo */
    request_styles();
    if(is_html){ js_start(doc); scripts_prefetch(); }
    request_images();
    if(css_pending){ waiting_css = 1; css_wait_since = sys_time_ms(); }
    else first_paint();
}

static void esc_html(Buf* b, const char* s){
    for(; *s; s++){
        if(*s == '<') buf_puts(b, "&lt;"); else if(*s == '>') buf_puts(b, "&gt;");
        else if(*s == '&') buf_puts(b, "&amp;"); else if(*s == '"') buf_puts(b, "&quot;"); else buf_putc(b, *s);
    }
}

/* paginas internas: vela:historico, vela:sobre */
static int internal_page(const char* url){
    if(!str_istarts(url, "vela:")) return 0;
    if(!strcmp(url, "vela:limpar-historico")){ hlog_clear(); url = "vela:historico"; }
    Buf b = {0};
    buf_puts(&b, "<html><head><title>");
    const char* css = "<style>body{font-family:sans-serif;margin:0;background:#f6f6f8;color:#1c1c1e}"
        ".c{max-width:860px;margin:36px auto;padding:24px 32px;background:white;border:1px solid #e2e2e7;border-radius:12px}"
        "h1{font-size:24px;margin:0 0 6px}p.s{color:#6e6e73;margin:0 0 18px}a{color:#1a73e8;text-decoration:none}"
        "li{margin:6px 0;list-style:none}span.t{color:#8e8e93;font-size:12px;display:inline-block;width:150px}"
        "td{padding:6px 12px 6px 0;vertical-align:top}td.k{color:#6e6e73;width:220px}</style>";
    if(!strcmp(url, "vela:historico")){
        buf_puts(&b, "Histórico</title>"); buf_puts(&b, css);
        buf_puts(&b, "</head><body><div class=\"c\"><h1>Histórico</h1><p class=\"s\">Guardado cifrado neste PC (preso ao TPM/DPAPI). "
                     "Copiado para outro PC, não abre. <a href=\"vela:limpar-historico\">Limpar histórico</a></p><ul style=\"padding:0\">");
        if(!nhlog) buf_puts(&b, "<li>Nenhuma página visitada ainda.</li>");
        for(int i = nhlog - 1; i >= 0; i--){
            time_t tt = (time_t)hlog[i].t; struct tm* tm = localtime(&tt);
            char ts[40]; if(tm) strftime(ts, sizeof ts, "%d/%m/%Y %H:%M", tm); else ts[0] = 0;
            buf_puts(&b, "<li><span class=\"t\">"); buf_puts(&b, ts); buf_puts(&b, "</span><a href=\"");
            esc_html(&b, hlog[i].url); buf_puts(&b, "\">"); esc_html(&b, hlog[i].title ? hlog[i].title : hlog[i].url);
            buf_puts(&b, "</a></li>");
        }
        buf_puts(&b, "</ul></div></body></html>");
    } else if(!strcmp(url, "vela:sobre")){
        buf_puts(&b, "Sobre o Vela</title>"); buf_puts(&b, css);
        buf_puts(&b, "</head><body><div class=\"c\"><h1>Vela</h1><p class=\"s\">Navegador com bloqueio de rastreadores e cookies de sessão protegidos.</p><table>");
        buf_printf(&b, "<tr><td class=\"k\">Rastreadores bloqueados</td><td>%lu nesta sessão</td></tr>", (unsigned long)vela_shield_blocked_count());
        const char* st = core_status == VELA_INIT_OK ? "perfil deste PC aberto (chave presa ao TPM/DPAPI)"
                       : core_status == VELA_INIT_FOREIGN_LOCKED ? "o perfil encontrado era de OUTRO PC ou usuário e foi bloqueado; este é um perfil novo"
                       : core_status == VELA_INIT_MEMORY_ONLY ? "cofre do sistema indisponível: sessão só em memória"
                       : "sessão privada (nada é gravado)";
        buf_puts(&b, "<tr><td class=\"k\">Perfil</td><td>"); esc_html(&b, st); buf_puts(&b, "</td></tr>");
#ifdef VELA_HOST
        buf_puts(&b, "<tr><td class=\"k\">Pasta do perfil</td><td>"); esc_html(&b, host_profile_dir()); buf_puts(&b, "</td></tr>");
#endif
        buf_puts(&b, "<tr><td class=\"k\">Cookies de login</td><td>só em memória, exceto sites \"manter conectado\"</td></tr>"
                     "<tr><td class=\"k\">Atalhos</td><td>Ctrl+L endereço, F5 recarregar, Alt+← voltar, Alt+Home início</td></tr>"
                     "<tr><td class=\"k\">Páginas</td><td><a href=\"vela:historico\">vela:historico</a></td></tr></table></div></body></html>");
    } else {
        buf_free(&b);
        return 0;
    }
    page_req = NULL;
    page_teardown();
    vela_set_url(url);
    doc = html_parse(b.p, b.n, url);
    buf_free(&b);
    relayout(); vela_title_changed();
    return 1;
}

static void load(const char* target, const char* method, const char* body, int blen, const char* ctype, int push){
    editing = 0;
    char url[URLMAX]; snprintf(url, sizeof url, "%s", target);
    char* clean = vela_shield_clean_url(url);        /* tira utm_*, fbclid, gclid... */
    if(clean){ snprintf(url, sizeof url, "%s", clean); vela_secret_free(clean); }
    /* mesmo documento, so muda o fragmento */
    const char* hash = strchr(url, '#');
    if(doc && hash && !body && strncmp(url, shown, (size_t)(hash - url)) == 0 && (shown[hash - url] == 0 || shown[hash - url] == '#')){
        vela_set_url(url);
        scroll_to_fragment(hash + 1);
        return;
    }
    if(push && shown[0] && strcmp(shown, url) != 0){
        if(nhist == HIST){ memmove(hist, hist + 1, sizeof(hist[0]) * (HIST - 1)); nhist--; }
        snprintf(hist[nhist++], URLMAX, "%s", shown);
    }
    /* o que estava na fila para a pagina anterior nao precisa mais ser baixado */
    __atomic_add_fetch(&net_gen, 1, __ATOMIC_ACQ_REL);
    nav_seq = ++nav_counter;
    nav_t0 = sys_time_ms();
    if(!strcmp(url, START_PAGE) || !strcmp(url, "about:blank")){
        page_req = NULL;
        page_teardown();
        shown[0] = 0; addr[0] = 0; addr_n = addr_cur = 0;
        app_title(&app, "Vela");
        return;
    }
    if(internal_page(url)) return;
    vela_set_url(url);
    PageReq* q = (PageReq*)calloc(1, sizeof *q);
    Req* r = req_new(url, 0); q->rq = *r; free(r); q->rq.f.url = q->rq.url;
    q->rq.rtype = VELA_RT_DOCUMENT;
    q->rq.gen = 0;                                  /* a pagina em si nao e cancelada pela fila */
    q->rq.task.done = html_done;
    q->nav = nav_seq; q->push = push;
    if(method){ q->rq.f.method = !strcmp(method, "POST") ? "POST" : "GET"; }
    if(body){
        q->body = (char*)malloc((size_t)blen + 1); memcpy(q->body, body, (size_t)blen);
        q->rq.f.body = q->body; q->rq.f.body_len = blen;
        q->rq.f.body_ctype = ctype && !strcmp(ctype, "multipart/form-data") ? ctype : "application/x-www-form-urlencoded";
    }
    page_req = q;
    net_submit(&q->rq);
}

static void go_back(void){
    if(!nhist) return;
    char u[URLMAX]; snprintf(u, sizeof u, "%s", hist[--nhist]);
    load(u, "GET", NULL, 0, NULL, 0);
}

static void tab_new(const char* url, int background);
static void do_pending(void){
    while(pend.on){
        pend.on = 0;
        char u[URLMAX]; snprintf(u, sizeof u, "%s", pend.url);
        char method[8]; snprintf(method, sizeof method, "%s", pend.method);
        char* body = pend.body; int blen = pend.blen; pend.body = NULL;
        char ctype[96]; snprintf(ctype, sizeof ctype, "%s", pend.ctype);
        int newtab = pend.newtab; pend.newtab = 0;
        if(newtab){ free(body); tab_new(u, newtab == 2); continue; }
        if(!strcmp(u, "vela:back")) go_back();
        else if(str_istarts(u, "http://") || str_istarts(u, "https://") || str_istarts(u, "about:") || str_istarts(u, "vela:"))
            load(u, method, body, blen, ctype[0] ? ctype : NULL, 1);
        else { char m[300]; snprintf(m, sizeof m, "Endereço não suportado: %s", u); vela_status(m); }
        free(body);
    }
}


/* ================================================================= abas
 * Cada aba guarda a sua pagina viva: DOM, runtime JS, imagens, folhas,
 * historico, rolagem. Trocar de aba troca esse estado (o estilo e o layout
 * sao refeitos para a nova). So a aba ativa roda JS, timers e rede; as outras
 * ficam congeladas. A politica (quem fica ativa, quando descartar por
 * memoria) e do nucleo Rust (crates/vela-tabs); aqui so se obedece:
 *   - aba descartada: so URL, rolagem e historico; recarrega ao voltar;
 *   - HTML que chega para uma aba em segundo plano fica guardado e e
 *     processado quando ela voltar;
 *   - aba trocada no meio da carga (folhas/scripts em voo) recarrega ao voltar. */
#define MAX_TABS 48
typedef struct Tab {
    u32 id;
    Doc* doc;
    JsState* js;
    ImageSet* images;
    char shown[URLMAX], addr[URLMAX]; int addr_n, addr_cur;
    char (*hist)[URLMAX]; int nhist;
    i32 scroll_y;
    Pend pend;
    u32 page_gen, nav_seq;
    SheetEntry* sheets; int nsheet, css_pending;
    ScState sc; Node* queued;
    PageReq* page_req; PageReq* parked;
    int waiting_css; u64 css_wait_since, nav_t0;
    char title[160];
    char lazy_url[URLMAX];        /* aberta em segundo plano: carrega ao ativar */
    int incomplete, discarded;
} Tab;
static Tab* tabs[MAX_TABS];
static int ntabs = 0;
static Tab* cur_tab = NULL;
static u64 tabs_tick_at = 0;

static Tab* tab_by_id(u32 id){ for(int i = 0; i < ntabs; i++) if(tabs[i]->id == id) return tabs[i]; return NULL; }

static int page_busy(void){ return waiting_css || css_pending || sc.active || page_req || pend.on; }

/* globais da pagina -> aba (e o modulo fica vazio) */
static void tab_store(Tab* t){
    t->doc = doc; doc = NULL;
    t->js = js_state_save();
    t->images = image_set_swap(NULL);
    memcpy(t->shown, shown, URLMAX); memcpy(t->addr, addr, URLMAX); t->addr_n = addr_n; t->addr_cur = addr_cur;
    memcpy(t->hist, hist, sizeof hist); t->nhist = nhist;
    t->scroll_y = scroll_y; t->pend = pend; memset(&pend, 0, sizeof pend);
    t->page_gen = page_gen; t->nav_seq = nav_seq;
    memcpy(t->sheets, sheet_cache, sizeof sheet_cache); t->nsheet = nsheet_cache; t->css_pending = css_pending;
    t->sc = sc; t->queued = queued_script;
    t->page_req = page_req; t->waiting_css = waiting_css; t->css_wait_since = css_wait_since; t->nav_t0 = nav_t0;
    t->incomplete = t->incomplete || waiting_css || css_pending || sc.active;
    shown[0] = addr[0] = 0; addr_n = addr_cur = 0; nhist = 0; scroll_y = 0;
    nsheet_cache = css_pending = 0; memset(&sc, 0, sizeof sc); queued_script = NULL;
    page_req = NULL; waiting_css = 0;
    styled_doc = NULL; css_forget_doc(); arena_reset(&frame_arena); dl.n = 0; dl.height = 0;
}

/* aba -> globais */
static void tab_load(Tab* t){
    doc = t->doc; t->doc = NULL;
    js_state_restore(t->js); t->js = NULL;
    image_set_swap(t->images);
    memcpy(shown, t->shown, URLMAX); memcpy(addr, t->addr, URLMAX); addr_n = t->addr_n; addr_cur = t->addr_cur;
    memcpy(hist, t->hist, sizeof hist); nhist = t->nhist;
    scroll_y = t->scroll_y; pend = t->pend;
    page_gen = t->page_gen; nav_seq = t->nav_seq;
    memcpy(sheet_cache, t->sheets, sizeof sheet_cache); nsheet_cache = t->nsheet; css_pending = t->css_pending;
    sc = t->sc; queued_script = t->queued;
    page_req = t->page_req; waiting_css = t->waiting_css; css_wait_since = t->css_wait_since; nav_t0 = t->nav_t0;
    styled_doc = NULL; css_forget_doc();
    editing = 0; page_dirty = 1; need_layout = 1;
}

/* libera a pagina de uma aba em segundo plano (descarte) */
static void tab_free_page(Tab* t){
    if(t->doc){ doc_free(t->doc); t->doc = NULL; }
    js_state_free(t->js); t->js = NULL;
    image_set_free(t->images); t->images = image_set_new();
    for(int i = 0; i < t->nsheet; i++) if(t->sheets[i].arena){ arena_reset(t->sheets[i].arena); free(t->sheets[i].arena); }
    t->nsheet = t->css_pending = 0;
    for(int i = 0; i < t->sc.npre; i++){ if(t->sc.pre[i]->ready) req_free(&t->sc.pre[i]->rq); else t->sc.pre[i]->orphan = 1; }
    memset(&t->sc, 0, sizeof t->sc); t->queued = NULL;
    if(t->parked){ free(t->parked->body); req_free(&t->parked->rq); t->parked = NULL; }
    t->page_req = NULL; t->waiting_css = 0;
}

static int tab_park(PageReq* q){
    for(int i = 0; i < ntabs; i++){
        Tab* t = tabs[i];
        if(t != cur_tab && t->page_req == q && t->nav_seq == q->nav){ t->parked = q; return 1; }
    }
    return 0;
}

static void tab_title_changed(void){
    if(!cur_tab) return;
    snprintf(cur_tab->title, sizeof cur_tab->title, "%s", doc && doc->title[0] ? doc->title : shown[0] ? shown : "Nova aba");
}

static void tabs_apply_actions(void);

/* torna `t` a aba ativa */
static void tab_switch(Tab* t){
    if(!t || t == cur_tab) return;
    if(cur_tab){ tab_title_changed(); tab_store(cur_tab); }
    cur_tab = t;
    tab_load(t);
    vela_tabs_activate(t->id, sys_time_ms());
    if(t->lazy_url[0]){
        char u[URLMAX]; snprintf(u, sizeof u, "%s", t->lazy_url); t->lazy_url[0] = 0;
        load(u, "GET", NULL, 0, NULL, 0);
    } else if(t->parked){
        PageReq* q = t->parked; t->parked = NULL;
        html_done(&q->rq.task);                     /* o HTML ja chegou: continua dali */
    } else if((t->incomplete || t->discarded) && shown[0]){
        pending_scroll = scroll_y;                  /* volta para onde estava, depois da 1a pintura */
        char u[URLMAX]; snprintf(u, sizeof u, "%s", shown);
        if(t->discarded){ page_teardown(); }
        load(u, "GET", NULL, 0, NULL, 0);
        if(t->discarded) vela_tabs_restored(t->id);
    } else if(doc) relayout();
    image_retry_failed();                           /* canceladas enquanto a aba estava atras */
    t->incomplete = t->discarded = 0;
    if(!editing){ snprintf(addr, sizeof addr, "%s", shown); addr_n = addr_cur = (int)strlen(addr); }
    vela_title_changed();
    tabs_apply_actions();
}

static Tab* tab_alloc(u32 id){
    if(ntabs >= MAX_TABS) return NULL;
    Tab* t = (Tab*)calloc(1, sizeof *t);
    t->id = id;
    t->hist = calloc(HIST, URLMAX);
    t->sheets = (SheetEntry*)calloc(MAX_SHEETS, sizeof(SheetEntry));
    t->images = image_set_new();
    snprintf(t->title, sizeof t->title, "Nova aba");
    tabs[ntabs++] = t;
    return t;
}

/* aba nova; `url` NULL = pagina inicial com a barra de endereco em foco */
static void tab_new(const char* url, int background){
    if(ntabs >= MAX_TABS){ vela_status("Abas demais: feche alguma."); return; }
    Tab* t = tab_alloc(vela_tabs_open(background, sys_time_ms()));
    if(!t) return;
    if(background){
        if(url){
            snprintf(t->lazy_url, sizeof t->lazy_url, "%s", url);
            snprintf(t->shown, sizeof t->shown, "%s", url);
            Url pu; snprintf(t->title, sizeof t->title, "%s", url_parse(url, &pu) ? pu.host : url);
        }
        tabs_apply_actions();
        return;
    }
    tab_switch(t);
    if(url) load(url, "GET", NULL, 0, NULL, 0);
    else { editing = 1; addr_all = 0; addr[0] = 0; addr_n = addr_cur = 0; }
}

static void tab_close(Tab* t){
    if(!t) return;
    u32 next = vela_tabs_close(t->id, sys_time_ms());
    if(t == cur_tab){
        page_req = NULL;
        page_teardown();
        tab_store(t);                               /* esvazia os globais */
        cur_tab = NULL;
    }
    tab_free_page(t);
    image_set_free(t->images);
    free(t->hist); free(t->sheets);
    for(int i = 0; i < ntabs; i++) if(tabs[i] == t){ memmove(tabs + i, tabs + i + 1, sizeof(tabs[0]) * (size_t)(ntabs - i - 1)); ntabs--; break; }
    free(t);
    Tab* n = tab_by_id(next);
    if(!n && ntabs) n = tabs[ntabs - 1];
    if(n){ if(!cur_tab) { cur_tab = NULL; } tab_switch(n); }
    else tab_new(NULL, 0);                          /* fechou a ultima: abre uma em branco */
}

/* acoes da politica (crates/vela-tabs) */
static void tabs_apply_actions(void){
    u32 id; int act;
    while(vela_tabs_poll(&id, &act)){
        Tab* t = tab_by_id(id);
        if(!t || t == cur_tab) continue;
        if(act == VELA_TAB_DISCARD && !t->discarded && !t->lazy_url[0]){
            tab_free_page(t);
            t->discarded = 1;
            printf("[vela] aba descartada (memoria/ociosa): %s\n", t->shown);
        }
        /* FREEZE/THAW: abas em segundo plano ja nao rodam nada; RESTORE: em tab_switch */
    }
}

/* a cada poucos segundos: memoria da aba ativa e politica */
static void tabs_tick(void){
    u64 now = sys_time_ms();
    if(now < tabs_tick_at) return;
    tabs_tick_at = now + 5000;
    if(cur_tab){
        u64 mem = (doc ? (u64)doc->arena.total : 0) + (u64)frame_arena.total + (u64)image_set_bytes(NULL);
        vela_tabs_set_info(cur_tab->id, mem, page_busy() ? VELA_TABF_LOADING : 0);
    }
    vela_tabs_tick(now, 0);
    tabs_apply_actions();
}

static Tab* tab_at(int i){ return tab_by_id(vela_tabs_at(i)); }
static int tab_pos(Tab* t){ return t ? vela_tabs_index(t->id) : -1; }

/* ---- barra de abas */
static i32 tab_w(void){
    i32 w = ntabs ? (app.w - 56) / ntabs : 240;
    return w > 240 ? 240 : w < 60 ? 60 : w;
}
static Rect tab_rect(int i){ return rect(8 + i * tab_w(), 6, tab_w() - 4, TABBAR - 6); }
static Rect tab_close_rect(int i){ Rect r = tab_rect(i); return rect(r.x + r.w - 24, r.y + 6, 18, 18); }
static Rect newtab_rect(void){ return rect(8 + ntabs * tab_w() + 2, 9, 26, 24); }

static void draw_tabs(Fb* fb, const Theme* th, i32 mx, i32 my){
    u32 strip = th->dark ? 0x1E1F23 : 0xDEDEE3, active = th->dark ? 0x2A2B30 : 0xF2F2F6;
    fb_fill(fb, rect(0, 0, app.w, TABBAR), strip);
    for(int i = 0; i < ntabs; i++){
        Tab* t = tab_at(i);
        if(!t) continue;
        Rect r = tab_rect(i);
        int on = t == cur_tab, hov = rect_has(r, mx, my);
        fb_round_rect(fb, rect(r.x, r.y, r.w, r.h + 10), 9, on ? active : hov ? (th->dark ? 0x26272B : 0xE9E9ED) : strip);
        if(!on && i + 1 < ntabs && tab_at(i + 1) != cur_tab) fb_fill(fb, rect(r.x + r.w + 1, r.y + 8, 1, r.h - 14), th->sep);
        const char* title = on ? (doc && doc->title[0] ? doc->title : shown[0] ? shown : "Nova aba") : t->title;
        Fb tf = *fb; fb_set_clip(&tf, rect(r.x + 10, r.y, r.w - 38, r.h));
        int busy = on ? loading : (t->page_req || t->parked != NULL);
        if(busy) fb_disc(fb, r.x + 14, r.y + r.h / 2, 3, th->accent, 255);
        text_draw(&tf, &FONT_SMALL, r.x + (busy ? 22 : 12), r.y + 8, title, t->discarded || t->lazy_url[0] ? th->text3 : th->text);
        Rect c = tab_close_rect(i);
        if(on || hov){
            if(rect_has(c, mx, my)) fb_round_rect(fb, c, 5, th->dark ? 0x3A3B40 : 0xD5D5DA);
            fb_line(fb, c.x + 5, c.y + 5, c.x + 12, c.y + 12, 1, th->text2, 255);
            fb_line(fb, c.x + 12, c.y + 5, c.x + 5, c.y + 12, 1, th->text2, 255);
        }
    }
    Rect nr = newtab_rect();
    if(rect_has(nr, mx, my)) fb_round_rect(fb, nr, 6, th->dark ? 0x3A3B40 : 0xD0D0D6);
    fb_line(fb, nr.x + 13, nr.y + 6, nr.x + 13, nr.y + 17, 2, th->text2, 255);
    fb_line(fb, nr.x + 7, nr.y + 12, nr.x + 19, nr.y + 12, 2, th->text2, 255);
}

/* clique na barra de abas; 1 se tratou */
static int tabs_click(i32 x, i32 y, int mods){
    if(y >= TABBAR) return 0;
    for(int i = 0; i < ntabs; i++){
        if(!rect_has(tab_rect(i), x, y)) continue;
        Tab* t = tab_at(i);
        if(rect_has(tab_close_rect(i), x, y) || (mods & MOD_CTRL)) tab_close(t);   /* x ou botao do meio */
        else tab_switch(t);
        return 1;
    }
    if(rect_has(newtab_rect(), x, y)) tab_new(NULL, 0);
    return 1;
}

static void tab_cycle(int d){
    if(ntabs < 2) return;
    int p = tab_pos(cur_tab);
    tab_switch(tab_at(((p + d) % ntabs + ntabs) % ntabs));
}

/* ---- sessao: as abas abertas voltam na proxima vez (cifrado no perfil);
 * so a ativa carrega, as outras quando forem clicadas */
static void session_save(void){
    Buf b = {0};
    if(cur_tab) tab_title_changed();
    for(int i = 0; i < ntabs; i++){
        Tab* t = tab_at(i);
        if(!t) continue;
        const char* u = t == cur_tab ? shown : t->shown;
        if(!str_istarts(u, "http://") && !str_istarts(u, "https://") && !str_istarts(u, "vela:")) continue;
        buf_printf(&b, "%c\t%s\t%s\n", t == cur_tab ? '*' : '-', u, t->title);
    }
    vela_profile_save("sessao", (const unsigned char*)(b.p ? b.p : ""), (size_t)b.n);
    if(b.p) memset(b.p, 0, (size_t)b.cap);
    buf_free(&b);
}
static int session_restore(void){
    size_t n = 0;
    unsigned char* d = vela_profile_load("sessao", &n);
    if(!d || !n){ if(d) vela_buffer_free(d, n); return 0; }
    char* s = (char*)malloc(n + 1); memcpy(s, d, n); s[n] = 0;
    vela_buffer_free(d, n);
    Tab* active = NULL; int count = 0;
    for(char* line = strtok(s, "\n"); line; line = strtok(NULL, "\n")){
        char* u = strchr(line, '\t'); if(!u) continue; *u++ = 0;
        char* ti = strchr(u, '\t'); if(ti) *ti++ = 0;
        Tab* t = tab_alloc(vela_tabs_open(1, sys_time_ms()));
        if(!t) break;
        snprintf(t->lazy_url, sizeof t->lazy_url, "%s", u);
        snprintf(t->shown, sizeof t->shown, "%s", u);
        if(ti && *ti) snprintf(t->title, sizeof t->title, "%s", ti);
        if(line[0] == '*') active = t;
        count++;
    }
    memset(s, 0, n); free(s);
    if(!count) return 0;
    tab_switch(active ? active : tabs[0]);
    return 1;
}

/* ---------------------------------------------------------- formularios */
void vela_submit(Node* form, Node* submitter){
    if(!doc || !form) return;
    const char* action = dom_attr(form, "action");
    if(submitter && dom_attr(submitter, "formaction")) action = dom_attr(submitter, "formaction");
    char target[URLMAX];
    if(!url_resolve(doc->url, action && *action ? action : vela_url(), target, sizeof target)) return;
    const char* m = dom_attr(form, "method");
    int post = m && str_ieq(m, "post");
    Buf q = {0};
    for(Node* n = form->first; n; n = dom_next_in_tree(n, form)){
        if(n->type != N_ELEM) continue;
        const char* name = dom_attr(n, "name");
        if(!name || !*name || dom_attr(n, "disabled")) continue;
        const char* val = NULL; Buf tmp = {0};
        if(dom_is(n, "input")){
            const char* t = dom_attr(n, "type"); if(!t) t = "text";
            if(str_ieq(t, "checkbox") || str_ieq(t, "radio")){
                int on = n->checked == 1 || (n->checked == 0 && dom_attr(n, "checked"));
                if(!on) continue;
                val = dom_attr(n, "value"); if(!val) val = "on";
            } else if(str_ieq(t, "submit") || str_ieq(t, "image") || str_ieq(t, "button")){
                if(n != submitter) continue;
                val = dom_attr(n, "value"); if(!val) val = "";
            } else if(str_ieq(t, "file") || str_ieq(t, "reset")) continue;
            else { val = n->value ? n->value : dom_attr(n, "value"); if(!val) val = ""; }
        } else if(dom_is(n, "button")){
            if(n != submitter) continue;
            val = dom_attr(n, "value"); if(!val) val = "";
        } else if(dom_is(n, "textarea")){
            if(n->value) val = n->value; else { dom_text_content(n, &tmp); val = tmp.p ? tmp.p : ""; }
        } else if(dom_is(n, "select")){
            Node* sel = NULL; Node* first = NULL;
            for(Node* o = n->first; o; o = dom_next_in_tree(o, n)){
                if(!dom_is(o, "option")) continue;
                if(!first) first = o;
                if(o->checked == 1 || (o->checked == 0 && dom_attr(o, "selected"))){ sel = o; break; }
            }
            if(!sel) sel = first;
            if(!sel) continue;
            val = dom_attr(sel, "value");
            if(!val){ dom_text_content(sel, &tmp); val = tmp.p ? tmp.p : ""; }
        } else continue;
        if(q.n) buf_putc(&q, '&');
        url_encode_component(&q, name, (int)strlen(name));
        buf_putc(&q, '=');
        url_encode_component(&q, val, (int)strlen(val));
        buf_free(&tmp);
    }
    if(post) vela_navigate(target, "POST", q.p ? q.p : "", q.n, "application/x-www-form-urlencoded");
    else {
        char* hsh = strchr(target, '#'); if(hsh) *hsh = 0;
        char* qm = strchr(target, '?'); if(qm) *qm = 0;
        char u[URLMAX]; snprintf(u, sizeof u, "%s?%s", target, q.p ? q.p : "");
        vela_navigate(u, NULL, NULL, 0, NULL);
    }
    buf_free(&q);
}

static Node* ancestor(Node* n, const char* tag){
    for(; n; n = n->parent) if(dom_is(n, tag)) return n;
    return NULL;
}
static void user_submit(Node* form, Node* submitter){
    if(js_enabled() && js_dispatch(form, "submit", 0, 0)) return;
    vela_submit(form, submitter);
}

static int is_text_input(Node* n){
    if(dom_is(n, "textarea")) return 1;
    if(!dom_is(n, "input")) return 0;
    const char* t = dom_attr(n, "type");
    if(!t) return 1;
    static const char* T[] = {"text", "search", "email", "url", "password", "tel", "number", "", NULL};
    for(int i = 0; T[i]; i++) if(str_ieq(t, T[i])) return 1;
    return 0;
}

/* clique na pagina: eventos do JS e depois a acao padrao */
static int click_mods = 0;               /* modificadores do clique atual */
static void page_click(i32 x, i32 y){
    Node* n = vela_hit(x, y);
    if(!n){ if(doc && doc->focus){ doc->focus = NULL; doc->dirty = 1; } return; }
    int prevented = 0;
    if(js_enabled()){
        js_dispatch(n, "mousedown", x, y);
        js_dispatch(n, "mouseup", x, y);
        prevented = js_dispatch(n, "click", x, y);
        if(pend.on) return;
    }
    Node* old_focus = doc->focus;
    doc->focus = is_text_input(n) ? n : NULL;
    if(old_focus != doc->focus) doc->dirty = 1;
    if(prevented) return;
    for(Node* a = n; a; a = a->parent){
        if(a->type != N_ELEM) continue;
        if(dom_is(a, "a") && dom_attr(a, "href")){
            const char* h = dom_attr(a, "href");
            if(str_istarts(h, "javascript:")){ js_eval_url(h + 11); return; }
            char u[URLMAX];
            if(!url_resolve(doc->url, h, u, sizeof u)) return;
            const char* tg = dom_attr(a, "target");
            if(click_mods & MOD_CTRL) vela_open_tab(u, 1);
            else if(tg && str_ieq(tg, "_blank")) vela_open_tab(u, 0);
            else vela_navigate(u, NULL, NULL, 0, NULL);
            return;
        }
        if(dom_is(a, "input")){
            const char* t = dom_attr(a, "type"); if(!t) t = "text";
            if(str_ieq(t, "submit") || str_ieq(t, "image")){ Node* f = ancestor(a, "form"); if(f) user_submit(f, a); return; }
            if(str_ieq(t, "checkbox")){ int on = a->checked == 1 || (a->checked == 0 && dom_attr(a, "checked")); a->checked = on ? -1 : 1; doc->dirty = 1; if(js_enabled()) js_dispatch(a, "change", 0, 0); return; }
            if(str_ieq(t, "radio")){
                const char* nm = dom_attr(a, "name");
                Node* scope = ancestor(a, "form"); if(!scope) scope = doc->root;
                for(Node* r = scope; r && nm; r = dom_next_in_tree(r, scope))
                    if(dom_is(r, "input") && r != a && dom_attr(r, "name") && !strcmp(dom_attr(r, "name"), nm)) r->checked = -1;
                a->checked = 1; doc->dirty = 1;
                if(js_enabled()) js_dispatch(a, "change", 0, 0);
                return;
            }
            return;
        }
        if(dom_is(a, "button")){
            const char* t = dom_attr(a, "type");
            if(!t || str_ieq(t, "submit")){ Node* f = ancestor(a, "form"); if(f) user_submit(f, a); }
            return;
        }
        if(dom_is(a, "select")){
            /* sem menu suspenso: cada clique passa para a proxima opcao */
            Node* opts[256]; int no = 0, cur = 0;
            for(Node* o = a->first; o && no < 256; o = dom_next_in_tree(o, a)) if(dom_is(o, "option")) opts[no++] = o;
            for(int i = 0; i < no; i++) if(opts[i]->checked == 1 || (opts[i]->checked == 0 && dom_attr(opts[i], "selected"))) cur = i;
            if(no){
                for(int i = 0; i < no; i++){ opts[i]->checked = -1; dom_del_attr(opts[i], "selected"); }
                opts[(cur + 1) % no]->checked = 1;
                dom_set_attr(doc, opts[(cur + 1) % no], "selected", "");
                doc->dirty = 1;
                if(js_enabled()) js_dispatch(a, "change", 0, 0);
            }
            return;
        }
        if(dom_is(a, "label")){
            const char* f = dom_attr(a, "for");
            Node* c = f ? dom_by_id(doc->root, f) : NULL;
            if(c && is_text_input(c)){ doc->focus = c; doc->dirty = 1; }
            return;
        }
        if(dom_is(a, "summary") && a->parent && dom_is(a->parent, "details")){
            if(dom_attr(a->parent, "open")) dom_del_attr(a->parent, "open"); else dom_set_attr(doc, a->parent, "open", "");
            doc->dirty = 1;
            return;
        }
    }
}

/* teclado num campo de texto da pagina */
static void field_key(WmEvent* e){
    Node* f = doc->focus;
    const char* v = f->value;
    Buf b = {0};
    if(!v){
        if(dom_is(f, "textarea")){ dom_text_content(f, &b); v = b.p ? b.p : ""; }
        else { v = dom_attr(f, "value"); if(!v) v = ""; }
    }
    char* s = (char*)malloc(strlen(v) + 8);
    strcpy(s, v);
    buf_free(&b);
    int changed = 0;
    char keyname[8] = "";
    if(e->ch >= 32){ int n = utf8_encode(e->ch, keyname); keyname[n] = 0; }
    if(js_enabled()){
        const char* kn = keyname[0] ? keyname : e->key == KEY_ENTER || e->key == KEY_KPENTER ? "Enter" : e->key == KEY_BACKSPACE ? "Backspace"
            : e->key == KEY_ESC ? "Escape" : e->key == KEY_TAB ? "Tab" : "Unidentified";
        int code = e->key == KEY_ENTER || e->key == KEY_KPENTER ? 13 : e->key == KEY_BACKSPACE ? 8 : e->key == KEY_ESC ? 27 : (e->ch < 128 ? (int)(e->ch >= 'a' && e->ch <= 'z' ? e->ch - 32 : e->ch) : 0);
        if(js_key(f, kn, code) || pend.on){ free(s); return; }
        if(!doc->focus){ free(s); return; }
    }
    if(e->key == KEY_BACKSPACE){
        int l = (int)strlen(s);
        while(l > 0 && ((u8)s[l - 1] & 0xC0) == 0x80) l--;
        if(l > 0){ s[l - 1] = 0; changed = 1; }
    } else if(e->key == KEY_ENTER || e->key == KEY_KPENTER){
        if(dom_is(f, "textarea")){ strcat(s, "\n"); changed = 1; }
        else { Node* form = ancestor(f, "form"); if(form){ f->value = arena_strdup(&doc->arena, s); free(s); user_submit(form, NULL); return; } }
    } else if(e->key == KEY_ESC){ doc->focus = NULL; doc->dirty = 1; }
    else if(e->ch >= 32 && strlen(s) < 2000){
        s = (char*)realloc(s, strlen(s) + 8);
        strcat(s, keyname); changed = 1;
    }
    if(changed){
        f->value = arena_strdup(&doc->arena, s);
        doc->dirty = 1;
        if(js_enabled()) js_dispatch(f, "input", 0, 0);
    }
    free(s);
}

/* ------------------------------------------------------------- desenho */
static Rect addr_rect(void){ return rect(96, TABBAR + 12, app.w - 200, 32); }
static Rect go_rect(void){ return rect(app.w - 92, TABBAR + 12, 76, 32); }
static Rect reload_rect(void){ return rect(54, TABBAR + 12, 32, 32); }
static Rect back_rect(void){ return rect(16, TABBAR + 12, 32, 32); }

static void draw_start(Fb* fb, const Theme* th){
    i32 top = TOP, cx = app.w / 2, cy = top + 120;
    fb_fill(fb, rect(0, top, app.w, app.h - top), th->win_bg);
    fb_disc(fb, cx, cy, 42, 0x1A84FF, 255);
    fb_disc(fb, cx, cy, 36, 0xFFFFFF, 255);
    static const i32 dx[12] = {0, 15, 26, 30, 26, 15, 0, -15, -26, -30, -26, -15};
    static const i32 dy[12] = {-30, -26, -15, 0, 15, 26, 30, 26, 15, 0, -15, -26};
    for(int k = 0; k < 12; k++) fb_line(fb, cx + dx[k] * 9 / 10, cy + dy[k] * 9 / 10, cx + dx[k], cy + dy[k], 2, 0xA0A0A8, 255);
    fb_line(fb, cx, cy, cx + 16, cy - 16, 7, 0xFF3B30, 255);
    fb_line(fb, cx, cy, cx - 16, cy + 16, 7, 0xC7C7CC, 255);
    fb_disc(fb, cx, cy, 4, 0x3A3A3C, 255);
    text_center(fb, &FONT_TITLE, rect(0, top + 166, app.w, 30), "Vela", th->text);
    text_center(fb, &FONT_UI, rect(0, top + 202, app.w, 20), "Digite um endereço ou uma pesquisa e pressione Enter.", th->text2);
    text_center(fb, &FONT_SMALL, rect(0, top + 232, app.w, 18), "Ex.: wikipedia.org,  news.ycombinator.com,  github.com", th->text3);
#ifdef VELA_HOST
    text_center(fb, &FONT_SMALL, rect(0, top + 252, app.w, 18), "vela:historico  -  vela:sobre  -  Ctrl+L endereço, F5 recarregar, Alt+← voltar", th->text3);
#else
    text_center(fb, &FONT_SMALL, rect(0, top + 252, app.w, 18), "Servidor local: no host, rode  python3 -m http.server 8080  e abra 10.0.2.2:8080", th->text3);
#endif
}

/* balao no canto inferior esquerdo: link sob o mouse ou aviso */
static void bubble_text(i32 mx, i32 my, char* out){
    out[0] = 0;
    if(notice[0] && sys_time_ms() < notice_until){ snprintf(out, URLMAX, "%s", notice); return; }
    notice[0] = 0;
    if(!doc || my < TOP || mx >= view_w) return;
    Node* n = vela_hit(mx, my - TOP);
    for(Node* a = n; a; a = a->parent)
        if(dom_is(a, "a") && dom_attr(a, "href")){ url_resolve(doc->url, dom_attr(a, "href"), out, URLMAX); return; }
}

static void draw(i32 mx, i32 my){
    Fb* fb = &app.fb;
    const Theme* th = &app.th;
    char bt[URLMAX]; bubble_text(mx, my, bt);
    int bubble_changed = strcmp(bt, bubble) != 0;
    if(!doc) draw_start(fb, th);
    else if(page_dirty){
        paint(fb, &dl, rect(0, TOP, view_w, app.h - TOP), rect(0, TOP, view_w, app.h - TOP), scroll_y, dl.bg);
        page_dirty = 0;
    } else if(bubble_changed && bubble_r.w){
        /* so apaga o balao antigo */
        paint(fb, &dl, rect(0, TOP, view_w, app.h - TOP), bubble_r, scroll_y, dl.bg);
    }
    if(doc){
        /* barra de rolagem */
        fb_fill(fb, rect(view_w, TOP, SCROLLBAR, app.h - TOP), th->dark ? 0x2A2B30 : 0xF0F0F3);
        if(dl.height > view_h){
            i32 th_h = view_h * view_h / dl.height; if(th_h < 24) th_h = 24;
            i32 ty = TOP + (i32)((i64)(view_h - th_h) * scroll_y / (dl.height - view_h));
            fb_round_rect(fb, rect(view_w + 2, ty + 2, SCROLLBAR - 4, th_h - 4), 3, th->dark ? 0x5A5B62 : 0xC4C4CA);
        }
        /* balao */
        snprintf(bubble, sizeof bubble, "%s", bt);
        bubble_r = rect(0, 0, 0, 0);
        if(bt[0]){
            i32 w = text_width(&FONT_SMALL, bt) + 16;
            if(w > view_w - 8) w = view_w - 8;
            bubble_r = rect(4, app.h - 26, w, 22);
            fb_round_rect(fb, bubble_r, 6, th->dark ? 0x2A2B30 : 0xF6F6F8);
            fb_round_border(fb, bubble_r, 6, th->ctrl_border, 255);
            Fb bf = *fb; fb_set_clip(&bf, rect(bubble_r.x + 8, bubble_r.y, bubble_r.w - 16, bubble_r.h));
            text_draw(&bf, &FONT_SMALL, bubble_r.x + 8, bubble_r.y + 3, bt, th->text2);
        }
    }
    /* barra de ferramentas */
    u32 bar = th->dark ? 0x2A2B30 : 0xF2F2F6;
    fb_fill(fb, rect(0, TABBAR, app.w, 55), bar);
    fb_hline(fb, 0, TABBAR + 55, app.w, th->sep, 255);
    Rect br = back_rect();
    if(nhist && rect_has(br, mx, my)) fb_round_rect(fb, br, 8, th->hover);
    u32 bc = nhist ? th->text2 : th->text3;
    fb_line(fb, br.x + 19, br.y + 9, br.x + 12, br.y + 16, 2, bc, 255);
    fb_line(fb, br.x + 12, br.y + 16, br.x + 19, br.y + 23, 2, bc, 255);
    Rect rr = reload_rect();
    if(rect_has(rr, mx, my)) fb_round_rect(fb, rr, 8, th->hover);
    fb_ring(fb, rr.x + 16, rr.y + 16, 8, 2, th->text2, 255);
    fb_fill(fb, rect(rr.x + 18, rr.y + 4, 7, 6), rect_has(rr, mx, my) ? th->hover : bar);
    fb_line(fb, rr.x + 20, rr.y + 6, rr.x + 24, rr.y + 9, 2, th->text2, 255);
    Rect ar = addr_rect();
    fb_round_rect(fb, ar, 9, th->field_bg);
    fb_round_border(fb, ar, 9, editing ? th->accent : th->ctrl_border, 255);
    int secure = !editing && str_istarts(shown, "https://");
    if(secure){
        /* cadeado */
        u32 lc = 0x1E8E3E;
        fb_ring(fb, ar.x + 16, ar.y + 13, 4, 2, lc, 255);
        fb_round_rect(fb, rect(ar.x + 10, ar.y + 14, 12, 9), 2, lc);
    } else fb_disc(fb, ar.x + 16, ar.y + 16, 5, th->text3, 255);
    Fb af = *fb; fb_set_clip(&af, rect(ar.x + 28, ar.y, ar.w - 36, ar.h));
    const char* shown_txt = addr;
    if(!editing && secure) shown_txt = addr + 8;                 /* sem "https://" */
    i32 tw = text_width(&FONT_UI, shown_txt);
    i32 off = 0;
    if(editing){ i32 cx = text_width_n(&FONT_UI, addr, addr_cur); if(cx > ar.w - 50) off = cx - (ar.w - 50); }
    else if(tw > ar.w - 40) off = 0;
    text_draw(&af, &FONT_UI, ar.x + 30 - off, ar.y + 7, shown_txt, th->text);
    if(editing && addr_all && addr_n){
        fb_fill_a(&af, rect(ar.x + 29 - off, ar.y + 6, text_width(&FONT_UI, addr) + 2, 21), th->accent, 70);
        text_draw(&af, &FONT_UI, ar.x + 30 - off, ar.y + 7, addr, th->text);
    } else if(editing){ i32 cx = ar.x + 30 - off + text_width_n(&FONT_UI, addr, addr_cur); fb_fill(&af, rect(cx, ar.y + 8, 2, 17), th->accent); }
    Rect gr = go_rect();
    ui_button(fb, gr, "Ir", th, 1, rect_has(gr, mx, my));
    /* carregando: linha fina de destaque sob a barra */
    if(loading) fb_fill(fb, rect(0, TABBAR + 55, app.w, 2), th->accent);
    draw_tabs(fb, th, mx, my);
}

/* ---------------------------------------------------------------- laco */
static void vela_main(void){
    app_init(&app, 7, "Vela", 900, 620);
    /* nucleo Rust; o Pulsar ainda nao tem cofre de chaves no kernel, entao o
     * perfil e efemero (cookies cifrados, so em memoria) */
    vela_core_harden();                              /* Linux/Windows: protege contra leitura de memoria; no Pulsar nao faz nada */
#ifdef VELA_HOST
    core_status = vela_core_init(host_private ? NULL : host_profile_dir());
    if(host_private) core_status = -2;
#else
    core_status = vela_core_init(NULL);
#endif
    if(core_status == -1) printf("[vela] nucleo Rust nao iniciou (sem entropia?)\n");
    if(core_status == VELA_INIT_FOREIGN_LOCKED)
        vela_status("Perfil de outro PC/usuário bloqueado: cookies e histórico dele não foram abertos.");
    if(core_status == VELA_INIT_MEMORY_ONLY) vela_status("Cofre do sistema indisponível: esta sessão fica só em memória.");
    hlog_load();
    css_init();
    work_init();
    view_w = app.w - SCROLLBAR; view_h = app.h - TOP;
    i32 lmx = -1, lmy = -1;
    i32 lw = app.w, lh = app.h;
#ifndef VELA_HOST
    tab_new(NULL, 0); editing = 0;
#endif
    draw(-1, -1);
    WmEvent e = app_commit(&app);
#ifdef VELA_HOST
    if(host_start_url){ char u[URLMAX]; url_from_input(host_start_url, u, sizeof u); tab_new(u, 0); }
    else if(host_private || !session_restore()){ tab_new(NULL, 0); editing = 0; }
    u64 shot_t0 = sys_time_ms(), idle_since = 0;
#endif
    for(;;){
        if(e.close){ session_save(); vela_core_shutdown(); sys_exit(); }
        int dirty = e.changed, go = 0, user = 0, urgent = 0;   /* urgent: clique/tecla (pode ter mudado o DOM) */
        if(e.changed) page_dirty = 1;
        if(app.w != lw || app.h != lh){ lw = app.w; lh = app.h; if(doc) need_layout = 1; dirty = 1; page_dirty = 1; }
        click_mods = e.mods;
        if(e.click && e.my < TABBAR){ tabs_click(e.mx, e.my, e.mods); e.click = 0; dirty = 1; user = urgent = 1; }
        if(e.key && (e.mods & MOD_CTRL)){
            int k = e.key, used = 1;
            if(k == KEY_T) tab_new(NULL, 0);
            else if(k == KEY_W) tab_close(cur_tab);
            else if(k == KEY_TAB) tab_cycle((e.mods & MOD_SHIFT) ? -1 : 1);
            else if(k >= KEY_1 && k <= KEY_8){ Tab* t = tab_at(k - KEY_1); if(t) tab_switch(t); }
            else if(k == KEY_9){ Tab* t = tab_at(ntabs - 1); if(t) tab_switch(t); }
            else if(k == KEY_L){ editing = 1; addr_all = 1; snprintf(addr, sizeof addr, "%s", shown); addr_n = addr_cur = (int)strlen(addr); }
            else used = 0;
            if(used){ e.key = 0; e.ch = 0; dirty = 1; user = urgent = 1; page_dirty = 1; }
        }
        if(e.click){
            user = urgent = 1;
            if(rect_has(addr_rect(), e.mx, e.my)){
                if(!editing){ editing = 1; addr_all = 1; snprintf(addr, sizeof addr, "%s", shown); addr_n = addr_cur = (int)strlen(addr); }
                else addr_all = 0;
                dirty = 1;
            } else { if(editing){ editing = 0; snprintf(addr, sizeof addr, "%s", shown); addr_n = addr_cur = (int)strlen(addr); } dirty = 1; }
            if(rect_has(go_rect(), e.mx, e.my)) go = 1;
            else if(rect_has(reload_rect(), e.mx, e.my)){ if(shown[0]) vela_navigate(shown, NULL, NULL, 0, NULL); }
            else if(rect_has(back_rect(), e.mx, e.my)) vela_navigate("vela:back", NULL, NULL, 0, NULL);
            else if(e.my >= TOP && e.mx < view_w && doc){ page_click(e.mx, e.my - TOP); dirty = 1; }
        }
        if(e.menu == APP_MENU_RELOAD && shown[0]) vela_navigate(shown, NULL, NULL, 0, NULL);
        if(e.menu == APP_MENU_CLEAR){ vela_navigate(START_PAGE, NULL, NULL, 0, NULL); }
        if(e.key){
            user = urgent = 1;
            if(editing){
                if(addr_all && (e.key == KEY_BACKSPACE || e.key == KEY_DELETE || (e.ch >= 32 && e.ch < 127))){
                    addr_n = addr_cur = 0; addr[0] = 0;
                    if(e.key == KEY_BACKSPACE || e.key == KEY_DELETE){ addr_all = 0; e.key = 0; e.ch = 0; }
                }
                if(e.key != KEY_ENTER && e.key != KEY_KPENTER) addr_all = 0;
                if(e.key == KEY_ENTER || e.key == KEY_KPENTER) go = 1;
                else if(e.key == KEY_BACKSPACE && addr_cur > 0){ memmove(addr + addr_cur - 1, addr + addr_cur, (size_t)(addr_n - addr_cur + 1)); addr_n--; addr_cur--; }
                else if(e.key == KEY_DELETE && addr_cur < addr_n){ memmove(addr + addr_cur, addr + addr_cur + 1, (size_t)(addr_n - addr_cur)); addr_n--; }
                else if(e.key == KEY_LEFT && addr_cur > 0) addr_cur--;
                else if(e.key == KEY_RIGHT && addr_cur < addr_n) addr_cur++;
                else if(e.key == KEY_HOME) addr_cur = 0;
                else if(e.key == KEY_END) addr_cur = addr_n;
                else if(e.key == KEY_ESC){ editing = 0; snprintf(addr, sizeof addr, "%s", shown); addr_n = addr_cur = (int)strlen(addr); }
                else if(e.ch >= 32 && e.ch < 127 && addr_n < URLMAX - 2){
                    memmove(addr + addr_cur + 1, addr + addr_cur, (size_t)(addr_n - addr_cur + 1));
                    addr[addr_cur++] = (char)e.ch; addr_n++;
                }
            } else if(doc && doc->focus) field_key(&e);
            else {
                int prevented = 0;
                if(js_enabled() && doc){
                    char kn[8] = "";
                    if(e.ch >= 32){ int n = utf8_encode(e.ch, kn); kn[n] = 0; }
                    const char* name = kn[0] ? kn : e.key == KEY_DOWN ? "ArrowDown" : e.key == KEY_UP ? "ArrowUp" : e.key == KEY_LEFT ? "ArrowLeft"
                        : e.key == KEY_RIGHT ? "ArrowRight" : e.key == KEY_ESC ? "Escape" : e.key == KEY_ENTER ? "Enter" : e.key == KEY_BACKSPACE ? "Backspace"
                        : e.key == KEY_PGDN ? "PageDown" : e.key == KEY_PGUP ? "PageUp" : e.key == KEY_HOME ? "Home" : e.key == KEY_END ? "End" : "Unidentified";
                    int code = e.key == KEY_DOWN ? 40 : e.key == KEY_UP ? 38 : e.key == KEY_LEFT ? 37 : e.key == KEY_RIGHT ? 39 : e.key == KEY_ESC ? 27
                        : e.key == KEY_ENTER ? 13 : (e.ch >= 'a' && e.ch <= 'z') ? (int)e.ch - 32 : (int)(e.ch < 128 ? e.ch : 0);
                    prevented = js_key(NULL, name, code);
                }
                if(!prevented){
                    if(e.key == KEY_DOWN) vela_scroll_to(scroll_y + 40);
                    else if(e.key == KEY_UP) vela_scroll_to(scroll_y - 40);
                    else if(e.key == KEY_PGDN || e.key == 57) vela_scroll_to(scroll_y + view_h - 40);
                    else if(e.key == KEY_PGUP) vela_scroll_to(scroll_y - view_h + 40);
                    else if(e.key == KEY_HOME) vela_scroll_to(0);
                    else if(e.key == KEY_END) vela_scroll_to(dl.height);
                    else if(e.key == KEY_BACKSPACE) vela_navigate("vela:back", NULL, NULL, 0, NULL);
                    else if(e.key == KEY_ENTER || e.key == KEY_KPENTER) go = !doc;
                    else if(e.ch > 32 && e.ch < 127 && !(e.mods & MOD_CTRL)){
                        editing = 1; addr_n = 0; addr[addr_n++] = (char)e.ch; addr[addr_n] = 0; addr_cur = 1;
                    }
                }
            }
            dirty = 1;
        }
        if(e.wheel){ vela_scroll_to(scroll_y - e.wheel * 60); dirty = 1; user = 1; }
        if(e.mx != lmx || e.my != lmy){
            /* so redesenha se mudar o que esta sob o mouse (botoes, balao do link) */
            if(e.my < TOP || lmy < TOP) dirty = 1;
            else if(doc){ char bt[URLMAX]; bubble_text(e.mx, e.my, bt); if(strcmp(bt, bubble)) dirty = 1; }
            lmx = e.mx; lmy = e.my;
        }
        if(notice[0] && sys_time_ms() >= notice_until) dirty = 1;
        if(go){
            char u[URLMAX];
            addr[addr_n] = 0;
            if(addr_n){ url_from_input(addr, u, sizeof u); vela_navigate(u, NULL, NULL, 0, NULL); }
            editing = 0;
        }
        if(pend.on){ do_pending(); dirty = 1; }
        tabs_tick();
        if(e.more){ e = app_peek(&app); continue; }      /* eventos primeiro */
        /* entregas das outras threads: HTML, folhas analisadas, imagens decodificadas */
        if(work_poll()) dirty = 1;
        if(image_pump()) need_layout = 1;
        image_events();
        if(font_pump()) need_layout = 1;
        if(waiting_css && doc && (css_pending == 0 || sys_time_ms() - css_wait_since > 5000)){ first_paint(); dirty = 1; }
        /* trabalho na thread principal: um script por volta */
        int busy = 0;
        if(doc && !user && !waiting_css && sc.active){ busy = 1; script_step(); if(pend.on){ do_pending(); dirty = 1; } }
        int next = -1;
        if(js_enabled() && doc && !sc.active && !waiting_css){
            u64 now = sys_time_ms();
            if(now - last_tick >= 15){
                last_tick = now;
                next = js_tick(now);
                run_queued_scripts();
                if(pend.on){ do_pending(); dirty = 1; }
            } else next = 15;
        }
        /* relayout: na hora se foi o usuario ou uma imagem; mudancas vindas do
         * JS esperam um intervalo de pelo menos 3x o custo do ultimo relayout
         * (min. 300 ms), para a pagina nao passar o tempo todo se refazendo */
        if(doc && !waiting_css && (doc->dirty || need_layout)){
            u64 gap = layout_cost * 3 > 300 ? layout_cost * 3 : 300;
            if(urgent || need_layout || sys_time_ms() - last_layout >= gap || (!busy && next < 0)){ relayout(); dirty = 1; }
            else busy = 1;
        }
        int was_loading = loading;
        loading = page_req || waiting_css || (doc && (sc.active || image_pending() || css_pending));
        if(page_req || work_busy() || css_pending) busy = 1;
        if(loading != was_loading) dirty = 1;
        if(page_dirty) dirty = 1;
#ifdef VELA_HOST
        /* modo captura (testes): pagina carregada e parada por 1,5 s, ou estourou o tempo */
        if(host_shot){
            u64 now = sys_time_ms();
            int settled = doc && !loading && !page_req && !pend.on;
            if(!settled) idle_since = 0; else if(!idle_since) idle_since = now;
            if((settled && now - idle_since > 1500) || now - shot_t0 > host_shot_wait){
                if(host_scroll > 0){ vela_scroll_to(host_scroll); page_dirty = 1; }
                draw(-1, -1); app_commit(&app);
                int ok = host_save_bmp(&app, host_shot) == 0;
                const char* dump = getenv("VELA_DUMP_HTML");          /* diagnostico: o DOM final */
                if(dump && doc){ Buf b = {0}; dom_serialize(doc->root, &b, 1); FILE* f = fopen(dump, "wb"); if(f){ fwrite(b.p, 1, (size_t)b.n, f); fclose(f); } buf_free(&b); }
                printf("[vela] captura %s: %s (%s)\n", ok ? "salva" : "FALHOU", host_shot, settled ? "pagina carregada" : "tempo esgotado");
                vela_core_shutdown();
                exit(ok ? 0 : 1);
            }
        }
#endif
        if(dirty){ draw(e.mx, e.my); e = app_commit(&app); }
        else if(busy){ sys_sleep(2); e = app_peek(&app); }
        else if(next >= 0 && next < 250){ sys_sleep((u64)(next < 30 ? next : 30)); e = app_peek(&app); }
        else e = app_poll(&app);
    }
}

/* troca para uma pilha propria de 1 MiB: o QuickJS e o layout recursivo
 * precisam de mais que os 256 KiB que o loader mapeia */
#ifndef VELA_HOST
static u8 big_stack[1 << 20] __attribute__((aligned(16)));
__attribute__((naked, noreturn)) static void run_on_stack(void (*fn)(void), void* top){
#if defined(__riscv)
    __asm__ volatile("mv sp, a1\n jr a0");
#elif defined(__x86_64__)
    __asm__ volatile("mov %rsi, %rsp\n push $0\n jmp *%rdi");
#else
    __asm__ volatile("mov sp, x1\n br x0");
#endif
}
#endif

#ifdef VELA_HOST
/* Windows/Linux:  vela [endereco] [--privado] [--console] [--captura arquivo.bmp] [--espera ms] */
static void host_main(void* arg){ (void)arg; vela_main(); }
int main(int argc, char** argv){
    int logging = 0;
    host_crash_handler();
    for(int i = 1; i < argc; i++){
        if(!strcmp(argv[i], "--privado")) host_private = 1;
        else if(!strcmp(argv[i], "--console")) host_console();
        else if(!strcmp(argv[i], "--log") && i + 1 < argc){ freopen(argv[++i], "w", stdout); setvbuf(stdout, NULL, _IONBF, 0); logging = 1; }
        else if(!strcmp(argv[i], "--captura") && i + 1 < argc) host_shot = argv[++i];
        else if(!strcmp(argv[i], "--espera") && i + 1 < argc) host_shot_wait = (u64)atoi(argv[++i]);
        else if(!strcmp(argv[i], "--rolar") && i + 1 < argc) host_scroll = atoi(argv[++i]);
        else if(argv[i][0] != '-') host_start_url = argv[i];
    }
    if(host_shot && !logging) host_console();
    /* pilha grande para QuickJS e layout recursivo, como no Pulsar */
    if(thread_spawn(host_main, NULL, 16u << 20) < 0) vela_main();
    for(;;) sys_sleep(1000);
}
#else
int main(void){
    run_on_stack(vela_main, big_stack + sizeof big_stack);
}
#endif
