/* grid.c — CSS Grid (CSS Grid Layout 1, a parte que a web usa de verdade).
 *
 *   faixas:      px % em rem fr auto min-content max-content minmax() fit-content()
 *                repeat(N | auto-fill | auto-fit, ...) e nomes de linha [a b]
 *   areas:       grid-template-areas, grid-area: nome  (linhas nome-start / nome-end)
 *   posicao:     grid-column / grid-row / grid-area com numero (negativo conta do
 *                fim), span N, span nome, nome de linha ou de area
 *   automatico:  grid-auto-flow row | column [dense]; linhas e colunas implicitas
 *                com grid-auto-rows / grid-auto-columns
 *   tamanhos:    algoritmo de faixas simplificado: base (minimo) e limite
 *                (maximo) por faixa, itens de varias faixas distribuem o que
 *                falta, fr divide a sobra, auto estica quando nao ha fr
 *   alinhamento: justify-items/-self, align-items/-self, justify-content
 *
 * O layout dos itens em si (blocos, flex, texto) e o mesmo do resto do motor:
 * este modulo so decide a area de cada item e chama layout_item_cb. */
#include "vela.h"
#include "grid.h"

#define GMAX 64                 /* faixas explicitas por eixo */
#define GLINES 48               /* nomes de linha */
#define GAREAS 48               /* areas nomeadas */

typedef enum { T_FIXED, T_FR, T_AUTO, T_MINC, T_MAXC, T_FITC } TType;
typedef struct { TType mint, maxt; i32 minv, maxv; } Track;      /* fr em centesimos */
typedef struct { char name[40]; int line; } LName;               /* linha 0-based */
typedef struct { char name[40]; int r0, r1, c0, c1; } GArea;    /* [r0, r1) x [c0, c1) */

typedef struct {
    Track t[GMAX]; int n;
    LName names[GLINES]; int nnames;
    int autorep_from, autorep_len;   /* faixas repetidas por auto-fit (zeradas se vazias) */
    int autofit;
} Axis;

/* ------------------------------------------------------------- leitura */
static const char* skip_ws(const char* p){ while(*p == ' ' || *p == '\t' || *p == '\n' || *p == '\r' || *p == ',') p++; return p; }

/* proximo token de faixa (respeita parenteses) */
static const char* next_tok(const char* p, const char** end){
    p = skip_ws(p);
    const char* q = p; int depth = 0;
    if(*q == '['){ while(*q && *q != ']') q++; if(*q) q++; *end = q; return p; }
    while(*q && (depth || (*q != ' ' && *q != '\t' && *q != '\n' && *q != '['))){
        if(*q == '(') depth++; else if(*q == ')'){ if(!depth) break; depth--; }
        q++;
    }
    *end = q;
    return p;
}

/* calc()/min()/max()/clamp() com px % em rem vw vh: valor em px */
static double calc_expr(const char** pp, const char* e, i32 pct_base, i32 font);
static double calc_atom(const char** pp, const char* e, i32 pct_base, i32 font){
    const char* p = *pp;
    while(p < e && *p == ' ') p++;
    if(p < e && *p == '('){ p++; double r = calc_expr(&p, e, pct_base, font); while(p < e && *p != ')') p++; if(p < e) p++; *pp = p; return r; }
    int fn = 0;
    if(e - p >= 5 && str_ieqn(p, "calc(", 5)){ fn = 1; p += 5; }
    else if(e - p >= 4 && str_ieqn(p, "min(", 4)){ fn = 2; p += 4; }
    else if(e - p >= 4 && str_ieqn(p, "max(", 4)){ fn = 3; p += 4; }
    else if(e - p >= 6 && str_ieqn(p, "clamp(", 6)){ fn = 4; p += 6; }
    if(fn){
        double args[3] = { 0, 0, 0 }; int na = 0;
        for(;;){
            double a = calc_expr(&p, e, pct_base, font);
            if(na < 3) args[na++] = a;
            while(p < e && *p == ' ') p++;
            if(p < e && *p == ','){ p++; continue; }
            if(p < e && *p == ')') p++;
            break;
        }
        *pp = p;
        if(fn == 1) return args[0];
        if(fn == 2){ double m = args[0]; for(int k = 1; k < na; k++) if(args[k] < m) m = args[k]; return m; }
        if(fn == 3){ double m = args[0]; for(int k = 1; k < na; k++) if(args[k] > m) m = args[k]; return m; }
        double lo = args[0], mid = args[1], hi = args[2];
        return mid < lo ? lo : mid > hi ? hi : mid;
    }
    double num = 0, frac = 0.1; int neg = 0;
    if(p < e && (*p == '-' || *p == '+')){ neg = *p == '-'; p++; }
    while(p < e && *p >= '0' && *p <= '9'){ num = num * 10 + (*p - '0'); p++; }
    if(p < e && *p == '.'){ p++; while(p < e && *p >= '0' && *p <= '9'){ num += (*p - '0') * frac; frac /= 10; p++; } }
    if(neg) num = -num;
    if(e - p >= 3 && str_ieqn(p, "rem", 3)){ num *= 16; p += 3; }
    else if(e - p >= 2 && str_ieqn(p, "em", 2)){ num *= font; p += 2; }
    else if(e - p >= 2 && str_ieqn(p, "px", 2)) p += 2;
    else if(e - p >= 2 && str_ieqn(p, "vw", 2)){ num = num * css_vw / 100; p += 2; }
    else if(e - p >= 2 && str_ieqn(p, "vh", 2)){ num = num * css_vh / 100; p += 2; }
    else if(p < e && *p == '%'){ num = pct_base >= BIG_GRID ? 0 : num * pct_base / 100; p++; }
    *pp = p;
    return num;
}
static double calc_term(const char** pp, const char* e, i32 pct_base, i32 font){
    double r = calc_atom(pp, e, pct_base, font);
    for(;;){
        const char* p = *pp; while(p < e && *p == ' ') p++;
        if(p < e && (*p == '*' || *p == '/')){
            char op = *p++; *pp = p;
            double b = calc_atom(pp, e, pct_base, font);
            r = op == '*' ? r * b : (b != 0 ? r / b : r);
        } else break;
    }
    return r;
}
static double calc_expr(const char** pp, const char* e, i32 pct_base, i32 font){
    double r = calc_term(pp, e, pct_base, font);
    for(;;){
        const char* p = *pp; while(p < e && *p == ' ') p++;
        if(p < e && (*p == '+' || *p == '-') && p + 1 < e && p[1] == ' '){
            char op = *p++; *pp = p;
            double b = calc_term(pp, e, pct_base, font);
            r = op == '+' ? r + b : r - b;
        } else break;
    }
    return r;
}

/* um valor de tamanho: 120px, 50%, 1.5fr, 2em, auto, min-content... */
static void size_val(const char* p, const char* e, i32 pct_base, i32 font, TType* t, i32* v){
    while(p < e && *p == ' ') p++;
    int len = (int)(e - p);
    if(len >= 4 && str_ieqn(p, "auto", 4)){ *t = T_AUTO; *v = 0; return; }
    if(len >= 11 && str_ieqn(p, "min-content", 11)){ *t = T_MINC; *v = 0; return; }
    if(len >= 11 && str_ieqn(p, "max-content", 11)){ *t = T_MAXC; *v = 0; return; }
    if(len >= 4 && (str_ieqn(p, "calc(", 5) || str_ieqn(p, "min(", 4) || str_ieqn(p, "max(", 4) || str_ieqn(p, "clamp(", 6))){
        const char* q = p;
        double r = calc_expr(&q, e, pct_base, font);
        *t = T_FIXED; *v = r > 0 ? (i32)(r + 0.5) : 0;
        return;
    }
    double num = 0, frac = 0.1; int neg = 0, seen = 0;
    const char* q = p;
    if(q < e && *q == '-'){ neg = 1; q++; }
    while(q < e && *q >= '0' && *q <= '9'){ num = num * 10 + (*q - '0'); q++; seen = 1; }
    if(q < e && *q == '.'){ q++; while(q < e && *q >= '0' && *q <= '9'){ num += (*q - '0') * frac; frac /= 10; q++; seen = 1; } }
    if(neg) num = -num;
    if(!seen){ *t = T_AUTO; *v = 0; return; }
    int ul = (int)(e - q);
    if(ul >= 2 && str_ieqn(q, "fr", 2)){ *t = T_FR; *v = (i32)(num * 100); return; }
    *t = T_FIXED;
    if(ul >= 3 && str_ieqn(q, "rem", 3)) *v = (i32)(num * 16);
    else if(ul >= 2 && str_ieqn(q, "em", 2)) *v = (i32)(num * font);
    else if(ul >= 2 && str_ieqn(q, "vw", 2)) *v = (i32)(num * css_vw / 100);
    else if(ul >= 2 && str_ieqn(q, "vh", 2)) *v = (i32)(num * css_vh / 100);
    else if(ul >= 1 && *q == '%') *v = pct_base >= BIG_GRID ? 0 : (i32)(num * pct_base / 100);
    else *v = (i32)num;
    if(*v < 0) *v = 0;
}

/* uma faixa: tamanho simples, minmax(a, b) ou fit-content(x) */
static Track track_of(const char* p, const char* e, i32 base, i32 font){
    Track t; memset(&t, 0, sizeof t);
    while(p < e && *p == ' ') p++;
    if((int)(e - p) > 7 && str_ieqn(p, "minmax(", 7)){
        const char* a = p + 7; const char* c = a; int depth = 0;
        while(c < e && (depth || *c != ',')){ if(*c == '(') depth++; else if(*c == ')') depth--; c++; }
        const char* b = c < e ? c + 1 : c; const char* be = e; while(be > b && be[-1] != ')') be--; if(be > b) be--;
        size_val(a, c, base, font, &t.mint, &t.minv);
        size_val(b, be, base, font, &t.maxt, &t.maxv);
        if(t.mint == T_FR){ t.mint = T_AUTO; t.minv = 0; }   /* fr nao vale como minimo */
        return t;
    }
    if((int)(e - p) > 12 && str_ieqn(p, "fit-content(", 12)){
        TType k; i32 v; size_val(p + 12, e - 1, base, font, &k, &v);
        t.mint = T_AUTO; t.maxt = T_FITC; t.maxv = v;
        return t;
    }
    size_val(p, e, base, font, &t.mint, &t.minv);
    t.maxt = t.mint; t.maxv = t.minv;
    if(t.mint == T_FR){ t.mint = T_AUTO; t.minv = 0; }       /* 1fr = minmax(auto, 1fr) */
    return t;
}

static void add_name(Axis* ax, const char* p, const char* e, int line){
    /* "[a b]" -> a, b na linha `line` */
    p++; if(e > p && e[-1] == ']') e--;
    while(p < e){
        while(p < e && *p == ' ') p++;
        const char* s = p; while(p < e && *p != ' ') p++;
        if(p > s && ax->nnames < GLINES){
            int l = (int)(p - s) < 39 ? (int)(p - s) : 39;
            memcpy(ax->names[ax->nnames].name, s, (size_t)l); ax->names[ax->nnames].name[l] = 0;
            ax->names[ax->nnames++].line = line;
        }
    }
}

/* le grid-template-columns/rows. `avail`: espaco do eixo (para auto-fill) */
static void parse_tracks(const char* spec, Axis* ax, i32 avail, i32 gap, i32 font){
    memset(ax, 0, sizeof *ax);
    ax->autorep_from = -1;
    if(!spec || str_istarts(spec, "none") || str_istarts(spec, "subgrid") || str_istarts(spec, "masonry")) return;
    const char* p = spec;
    while(*p && ax->n < GMAX){
        const char* e; const char* s = next_tok(p, &e);
        if(s == e){ if(!*e) break; p = e + 1; continue; }
        if(*s == '['){ add_name(ax, s, e, ax->n); p = e; continue; }
        if((int)(e - s) > 7 && str_ieqn(s, "repeat(", 7)){
            const char* a = s + 7;
            int autofill = str_istarts(a, "auto-fill"), autofit = str_istarts(a, "auto-fit");
            int count = (autofill || autofit) ? 0 : atoi(a);
            while(a < e && *a != ',') a++;
            if(a < e) a++;
            const char* body_end = e - 1;                     /* sem o ")" final */
            /* faixas do corpo */
            Track body[16]; int nb = 0;
            const char* b = a;
            LName bnames[8]; int nbn = 0;
            while(b < body_end && nb < 16){
                const char* be; const char* bs = next_tok(b, &be);
                if(be > body_end) be = body_end;
                if(bs >= be) break;
                if(*bs == '['){
                    if(nbn < 8){ int l = (int)(be - bs - 2); if(l > 39) l = 39; if(l < 0) l = 0; memcpy(bnames[nbn].name, bs + 1, (size_t)l); bnames[nbn].name[l] = 0; bnames[nbn++].line = nb; }
                    b = be; continue;
                }
                body[nb++] = track_of(bs, be, avail, font);
                b = be;
            }
            if(!nb){ p = e; continue; }
            if(autofill || autofit){
                /* quantas repeticoes cabem: pelo minimo fixo (ou maximo fixo) de cada faixa */
                i32 one = 0;
                for(int k = 0; k < nb; k++){
                    i32 m = body[k].mint == T_FIXED ? body[k].minv : body[k].maxt == T_FIXED ? body[k].maxv : 0;
                    one += m;
                }
                one += gap * nb;
                if(one <= gap * nb || avail >= BIG_GRID) count = 1;
                else { count = (int)((avail + gap) / one); if(count < 1) count = 1; }
                ax->autorep_from = ax->n; ax->autofit = autofit;
            }
            if(count > GMAX) count = GMAX;
            for(int r = 0; r < count && ax->n < GMAX; r++){
                for(int k = 0; k < nbn; k++) if(ax->nnames < GLINES){ ax->names[ax->nnames] = bnames[k]; ax->names[ax->nnames++].line = ax->n + bnames[k].line; }
                for(int k = 0; k < nb && ax->n < GMAX; k++) ax->t[ax->n++] = body[k];
            }
            if(ax->autorep_from >= 0 && ax->autorep_len == 0) ax->autorep_len = ax->n - ax->autorep_from;
            p = e;
            continue;
        }
        ax->t[ax->n++] = track_of(s, e, avail, font);
        p = e;
    }
}

/* grid-template-areas: "a a b" "c c b" */
static int parse_areas(const char* spec, GArea* out, int* rows, int* cols){
    int na = 0, r = 0, maxc = 0;
    *rows = *cols = 0;
    if(!spec || str_istarts(spec, "none")) return 0;
    for(const char* p = spec; *p; p++){
        if(*p != '"' && *p != '\'') continue;
        char q = *p++;
        int c = 0;
        while(*p && *p != q){
            while(*p == ' ') p++;
            if(!*p || *p == q) break;
            const char* s = p; while(*p && *p != ' ' && *p != q) p++;
            int l = (int)(p - s);
            if(!(l >= 1 && s[0] == '.')){
                char name[40]; int ll = l < 39 ? l : 39; memcpy(name, s, (size_t)ll); name[ll] = 0;
                int k = 0; for(; k < na; k++) if(!strcmp(out[k].name, name)) break;
                if(k == na && na < GAREAS){ snprintf(out[na].name, sizeof out[na].name, "%s", name); out[na].r0 = r; out[na].r1 = r + 1; out[na].c0 = c; out[na].c1 = c + 1; na++; }
                else if(k < na){
                    if(r + 1 > out[k].r1) out[k].r1 = r + 1;
                    if(c + 1 > out[k].c1) out[k].c1 = c + 1;
                    if(c < out[k].c0) out[k].c0 = c;
                }
            }
            c++;
        }
        if(c > maxc) maxc = c;
        r++;
        if(!*p) break;
    }
    *rows = r; *cols = maxc;
    return na;
}

/* ------------------------------------------------------------ posicao */
typedef struct { int kind; int n; char name[40]; } GLine;   /* kind: 0 auto, 1 numero, 2 span, 3 nome, 4 span nome */

static void parse_line(const char* p, const char* e, GLine* g){
    memset(g, 0, sizeof *g);
    while(p < e && *p == ' ') p++;
    while(e > p && e[-1] == ' ') e--;
    if(p >= e || str_ieqn(p, "auto", 4)) return;
    int span = 0;
    if((int)(e - p) >= 4 && str_ieqn(p, "span", 4)){ span = 1; p += 4; while(p < e && *p == ' ') p++; }
    int num = 0, has_num = 0, neg = 0;
    const char* q = p;
    if(q < e && *q == '-'){ neg = 1; q++; }
    while(q < e && *q >= '0' && *q <= '9'){ num = num * 10 + (*q - '0'); q++; has_num = 1; }
    if(has_num && (q >= e || *q == ' ')){
        g->kind = span ? 2 : 1; g->n = neg ? -num : num;
        if(g->kind == 2 && g->n < 1) g->n = 1;
        return;
    }
    int l = (int)(e - p) < 39 ? (int)(e - p) : 39;
    memcpy(g->name, p, (size_t)l); g->name[l] = 0;
    g->kind = span ? 4 : 3; g->n = 1;
}

/* "a / b" -> as duas pontas */
static void parse_pair(const char* v, GLine* a, GLine* b){
    memset(a, 0, sizeof *a); memset(b, 0, sizeof *b);
    if(!v) return;
    const char* sl = strchr(v, '/');
    const char* e = v + strlen(v);
    parse_line(v, sl ? sl : e, a);
    if(sl) parse_line(sl + 1, e, b);
    else if(a->kind == 3){ *b = *a; }               /* "nome" sozinho: ate nome-end */
}

/* linha de grade (0-based) para um nome: nome de linha, area-start/-end */
static int find_line(const Axis* ax, const GArea* areas, int na, int is_row, const char* name, int end_side){
    for(int k = 0; k < ax->nnames; k++) if(!strcmp(ax->names[k].name, name)) return ax->names[k].line;
    char base[40]; snprintf(base, sizeof base, "%s", name);
    int want_end = end_side;
    int l = (int)strlen(base);
    if(l > 6 && !strcmp(base + l - 6, "-start")){ base[l - 6] = 0; want_end = 0; }
    else if(l > 4 && !strcmp(base + l - 4, "-end")){ base[l - 4] = 0; want_end = 1; }
    for(int k = 0; k < na; k++) if(!strcmp(areas[k].name, base))
        return is_row ? (want_end ? areas[k].r1 : areas[k].r0) : (want_end ? areas[k].c1 : areas[k].c0);
    /* area implicita pelos nomes de linha: "content" -> [content-start] / [content-end] */
    char nm[48]; snprintf(nm, sizeof nm, "%s%s", base, want_end ? "-end" : "-start");
    for(int k = 0; k < ax->nnames; k++) if(!strcmp(ax->names[k].name, nm)) return ax->names[k].line;
    return -1;
}

/* resolve inicio/fim (0-based, fim exclusivo). -1 no inicio = automatico (devolve o span) */
static int resolve(const GLine* s, const GLine* e, const Axis* ax, const GArea* areas, int na, int is_row, int nexp, int* start, int* span){
    int a = -1, b = -1, sp = 1;
    if(s->kind == 1) a = s->n > 0 ? s->n - 1 : nexp + 1 + s->n;
    else if(s->kind == 3) a = find_line(ax, areas, na, is_row, s->name, 0);
    if(e->kind == 1) b = e->n > 0 ? e->n - 1 : nexp + 1 + e->n;
    else if(e->kind == 3) b = find_line(ax, areas, na, is_row, e->name, 1);
    if(s->kind == 2 || s->kind == 4) sp = s->n;
    if(e->kind == 2 || e->kind == 4) sp = e->n;
    if(a >= 0 && b >= 0){ if(b < a){ int t = a; a = b; b = t; } if(b == a) b = a + 1; *start = a; *span = b - a; return 1; }
    if(a >= 0){ *start = a; *span = sp; return 1; }
    if(b >= 0){ *start = b - sp < 0 ? 0 : b - sp; *span = sp; return 1; }
    *start = -1; *span = sp;
    return 0;
}

/* ---------------------------------------------------------- ocupacao */
typedef struct { u8* cell; int rows, cols; } Occ;
static void occ_grow(Occ* o, int rows){
    if(rows <= o->rows) return;
    int nr = o->rows ? o->rows : 8; while(nr < rows) nr *= 2;
    o->cell = (u8*)realloc(o->cell, (size_t)nr * (size_t)o->cols);
    memset(o->cell + (size_t)o->rows * (size_t)o->cols, 0, (size_t)(nr - o->rows) * (size_t)o->cols);
    o->rows = nr;
}
static int occ_free(Occ* o, int r, int c, int rs, int cs){
    if(c < 0 || c + cs > o->cols) return 0;
    occ_grow(o, r + rs);
    for(int i = r; i < r + rs; i++) for(int j = c; j < c + cs; j++) if(o->cell[(size_t)i * (size_t)o->cols + (size_t)j]) return 0;
    return 1;
}
static void occ_mark(Occ* o, int r, int c, int rs, int cs){
    occ_grow(o, r + rs);
    for(int i = r; i < r + rs; i++) for(int j = c; j < c + cs; j++) o->cell[(size_t)i * (size_t)o->cols + (size_t)j] = 1;
}

/* ------------------------------------------------------- tamanhos */
typedef struct { i32 base, limit; int fr; int grows; } Size;     /* fr em centesimos */

static void init_sizes(Size* sz, const Track* t, int n){
    for(int k = 0; k < n; k++){
        Size* s = &sz[k];
        memset(s, 0, sizeof *s);
        s->base = t[k].mint == T_FIXED ? t[k].minv : 0;
        if(t[k].maxt == T_FIXED){ s->limit = t[k].maxv; if(s->limit < s->base) s->limit = s->base; }
        else if(t[k].maxt == T_FR){ s->fr = t[k].maxv > 0 ? t[k].maxv : 100; s->limit = BIG_GRID; }
        else if(t[k].maxt == T_FITC){ s->limit = t[k].maxv; s->grows = 1; }
        else { s->limit = -1; s->grows = 1; }      /* auto / max-content: decidido pelos itens */
    }
}

/* itens de uma faixa so: base >= min-content, limite >= max-content */
static void size_single(Size* sz, const Track* t, int k, i32 mn, i32 mx){
    Size* s = &sz[k];
    if(t[k].mint == T_AUTO || t[k].mint == T_MINC){ if(mn > s->base) s->base = mn; }
    else if(t[k].mint == T_MAXC){ if(mx > s->base) s->base = mx; }
    if(t[k].maxt == T_AUTO || t[k].maxt == T_MAXC){ if(mx > s->limit) s->limit = mx; }
    else if(t[k].maxt == T_MINC){ if(mn > s->limit) s->limit = mn; }
    else if(t[k].maxt == T_FITC){ i32 f = mx < t[k].maxv ? mx : t[k].maxv; if(f < mn) f = mn; if(f > s->limit || s->limit == t[k].maxv) s->limit = f; }
}

/* itens de varias faixas: o que falta de minimo vai para as faixas que crescem */
static void size_span(Size* sz, int from, int n, i32 gap, i32 need){
    i32 have = gap * (n - 1); int growers = 0;
    for(int k = from; k < from + n; k++){ have += sz[k].base; if(sz[k].grows && !sz[k].fr) growers++; }
    if(need <= have) return;
    i32 extra = need - have;
    if(!growers){ for(int k = from; k < from + n; k++) if(sz[k].fr) growers++; }
    if(!growers) growers = n;
    for(int k = from; k < from + n; k++){
        int take = (sz[k].grows && !sz[k].fr) || growers == n || (sz[k].fr && growers != n);
        if(take){ sz[k].base += extra / growers; if(sz[k].limit >= 0 && sz[k].limit < sz[k].base && !sz[k].fr) sz[k].limit = sz[k].base; }
    }
}

/* espaco final das faixas: crescimento ate o limite, fr divide a sobra */
static void finish_sizes(Size* sz, int n, i32 avail, i32 gap, int stretch_auto){
    for(int k = 0; k < n; k++) if(sz[k].limit < 0) sz[k].limit = sz[k].base;
    i32 used = gap * (n > 0 ? n - 1 : 0);
    for(int k = 0; k < n; k++) used += sz[k].base;
    if(avail >= BIG_GRID){
        /* tamanho indefinido (medicao): cada faixa no limite; fr no max-content */
        for(int k = 0; k < n; k++) if(!sz[k].fr && sz[k].limit < BIG_GRID) sz[k].base = sz[k].limit > sz[k].base ? sz[k].limit : sz[k].base;
        return;
    }
    i32 free_sp = avail - used;
    /* 1) faixas nao fr crescem ate o limite */
    for(int pass = 0; pass < 4 && free_sp > 0; pass++){
        int g = 0;
        for(int k = 0; k < n; k++) if(!sz[k].fr && sz[k].base < sz[k].limit) g++;
        if(!g) break;
        i32 share = free_sp / g; if(share < 1) share = 1;
        for(int k = 0; k < n && free_sp > 0; k++){
            if(sz[k].fr || sz[k].base >= sz[k].limit) continue;
            i32 d = sz[k].limit - sz[k].base; if(d > share) d = share; if(d > free_sp) d = free_sp;
            sz[k].base += d; free_sp -= d;
        }
    }
    /* 2) fr: a sobra dividida pelos pesos; faixa cujo minimo e maior sai da divisao */
    int tot_fr = 0;
    for(int k = 0; k < n; k++) tot_fr += sz[k].fr;
    if(tot_fr){
        i32 space = free_sp; for(int k = 0; k < n; k++) if(sz[k].fr) space += sz[k].base;
        int fr_left = tot_fr; u8 fixed[GMAX * 2]; memset(fixed, 0, sizeof fixed);
        for(int it = 0; it < 4; it++){
            int changed = 0;
            for(int k = 0; k < n; k++){
                if(!sz[k].fr || fixed[k]) continue;
                i32 want = fr_left ? (i32)((i64)space * sz[k].fr / fr_left) : 0;
                if(sz[k].base > want){ fixed[k] = 1; space -= sz[k].base; fr_left -= sz[k].fr; changed = 1; }
            }
            if(!changed) break;
        }
        for(int k = 0; k < n; k++){
            if(!sz[k].fr || fixed[k]) continue;
            i32 want = fr_left ? (i32)((i64)space * sz[k].fr / fr_left) : 0;
            if(want > sz[k].base) sz[k].base = want;
        }
        return;
    }
    /* 3) sem fr: auto estica para preencher (justify/align-content: normal) */
    if(stretch_auto && free_sp > 0){
        int g = 0; for(int k = 0; k < n; k++) if(sz[k].grows) g++;
        for(int k = 0; k < n && g; k++) if(sz[k].grows) sz[k].base += free_sp / g;
    }
}

/* --------------------------------------------------------------- grid */
typedef struct { int r, c, rs, cs; i32 mn, mx, h; } Place;

i32 grid_layout(Node* e, i32 cx, i32 cy, i32 cw, i32* extent, const GridCb* cb){
    const Style* s = e->cs;
    GridItem* it; int n = cb->collect(e, &it, cw);
    i32 font = s->font_size ? s->font_size : 16;
    int measuring = cw >= BIG_GRID / 2;
    i32 gap_c = cb->res(s->gap_col, measuring ? 0 : cw), gap_r = cb->res(s->gap_row, measuring ? 0 : cw);
    Axis cols, rows;
    parse_tracks(s->grid_cols, &cols, measuring ? BIG_GRID : cw, gap_c, font);
    i32 hdef = s->height.kind == L_VAL && s->height.pct == 0 ? s->height.px : -1;
    parse_tracks(s->grid_rows, &rows, hdef >= 0 ? hdef : BIG_GRID, gap_r, font);
    GArea areas[GAREAS]; int ar_rows = 0, ar_cols = 0;
    int na = parse_areas(s->grid_areas, areas, &ar_rows, &ar_cols);
    int ncol_exp = cols.n > ar_cols ? cols.n : ar_cols;
    int nrow_exp = rows.n > ar_rows ? rows.n : ar_rows;
    Axis acols, arows;                                          /* faixas implicitas */
    parse_tracks(s->grid_acols ? s->grid_acols : "auto", &acols, measuring ? BIG_GRID : cw, gap_c, font);
    parse_tracks(s->grid_arows ? s->grid_arows : "auto", &arows, BIG_GRID, gap_r, font);
    if(!acols.n){ acols.n = 1; acols.t[0].mint = acols.t[0].maxt = T_AUTO; }
    if(!arows.n){ arows.n = 1; arows.t[0].mint = arows.t[0].maxt = T_AUTO; }
    int col_flow = s->grid_flow & 1, dense = (s->grid_flow & 2) != 0;

    /* ---- 1) posicao de cada item */
    Place* pl = (Place*)calloc((size_t)(n > 0 ? n : 1), sizeof(Place));
    int maxc = ncol_exp > 0 ? ncol_exp : 1, maxr = nrow_exp;
    for(int i = 0; i < n; i++){
        GLine cs0, ce0, rs0, re0;
        if(it[i].text){ memset(&cs0, 0, sizeof cs0); ce0 = rs0 = re0 = cs0; }
        else {
            const Style* is = it[i].n->cs;
            if(is->grid_area && !strchr(is->grid_area, '/')){
                /* grid-area: nome -> as quatro pontas pelo nome */
                parse_line(is->grid_area, is->grid_area + strlen(is->grid_area), &rs0);
                cs0 = rs0; re0 = rs0; ce0 = rs0;
            } else {
                parse_pair(is->grid_cs, &cs0, &ce0);
                parse_pair(is->grid_rs, &rs0, &re0);
                if(is->grid_ce){ GLine t; parse_line(is->grid_ce, is->grid_ce + strlen(is->grid_ce), &t); ce0 = t; }
                if(is->grid_re){ GLine t; parse_line(is->grid_re, is->grid_re + strlen(is->grid_re), &t); re0 = t; }
            }
        }
        int c0, cspan, r0, rspan;
        int cdef = resolve(&cs0, &ce0, &cols, areas, na, 0, ncol_exp, &c0, &cspan);
        int rdef = resolve(&rs0, &re0, &rows, areas, na, 1, nrow_exp, &r0, &rspan);
        if(cspan > GMAX) cspan = GMAX;
        if(rspan > 1000) rspan = 1000;
        pl[i].c = cdef ? c0 : -1; pl[i].cs = cspan;
        pl[i].r = rdef ? r0 : -1; pl[i].rs = rspan;
        if(cdef && c0 + cspan > maxc) maxc = c0 + cspan;
        if(!cdef && cspan > maxc) maxc = cspan;
        if(rdef && r0 + rspan > maxr) maxr = r0 + rspan;
    }
    if(maxc > GMAX * 2) maxc = GMAX * 2;
    /* fluxo por colunas: troca os eixos so para o posicionamento */
    Occ occ; memset(&occ, 0, sizeof occ);
    int lanes = col_flow ? (maxr > 0 ? maxr : 1) : maxc;       /* largura da "faixa transversal" */
    occ.cols = lanes;
    #define PR(i) (col_flow ? pl[i].c : pl[i].r)
    #define PC(i) (col_flow ? pl[i].r : pl[i].c)
    #define SR(i) (col_flow ? pl[i].cs : pl[i].rs)
    #define SC(i) (col_flow ? pl[i].rs : pl[i].cs)
    #define SET(i, rr, cc) do { if(col_flow){ pl[i].c = (rr); pl[i].r = (cc); } else { pl[i].r = (rr); pl[i].c = (cc); } } while(0)
    for(int i = 0; i < n; i++) if(SC(i) > lanes){ if(col_flow) pl[i].rs = lanes; else pl[i].cs = lanes; }
    /* a) totalmente definidos */
    for(int i = 0; i < n; i++) if(PR(i) >= 0 && PC(i) >= 0){ if(PC(i) + SC(i) > lanes) SET(i, PR(i), lanes - SC(i)); occ_mark(&occ, PR(i), PC(i), SR(i), SC(i)); }
    /* b) linha (do fluxo) definida: primeira coluna livre nela */
    for(int i = 0; i < n; i++){
        if(PR(i) < 0 || PC(i) >= 0) continue;
        int c = 0; while(c + SC(i) <= lanes && !occ_free(&occ, PR(i), c, SR(i), SC(i))) c++;
        if(c + SC(i) > lanes) c = 0;
        SET(i, PR(i), c); occ_mark(&occ, PR(i), c, SR(i), SC(i));
    }
    /* c) o resto pelo cursor */
    int cr = 0, cc = 0;
    for(int i = 0; i < n; i++){
        if(PR(i) >= 0) continue;
        if(dense){ cr = 0; cc = 0; }
        if(PC(i) >= 0){
            int c = PC(i);
            if(c < cc) cr++;
            while(!occ_free(&occ, cr, c, SR(i), SC(i))) cr++;
            SET(i, cr, c); cc = c + SC(i);
        } else {
            for(;;){
                if(cc + SC(i) > lanes){ cc = 0; cr++; }
                if(occ_free(&occ, cr, cc, SR(i), SC(i))) break;
                cc++;
            }
            SET(i, cr, cc); cc += SC(i);
        }
        occ_mark(&occ, PR(i), PC(i), SR(i), SC(i));
    }
    free(occ.cell);
    #undef PR
    #undef PC
    #undef SR
    #undef SC
    #undef SET
    int ncols = maxc, nrows = nrow_exp;
    for(int i = 0; i < n; i++){
        if(pl[i].c + pl[i].cs > ncols) ncols = pl[i].c + pl[i].cs;
        if(pl[i].r + pl[i].rs > nrows) nrows = pl[i].r + pl[i].rs;
    }
    if(ncols > GMAX * 2) ncols = GMAX * 2;
    if(nrows < 1) nrows = 1;

    /* faixas finais: explicitas + implicitas (auto-fit: repeticoes vazias somem) */
    Track* ct = (Track*)calloc((size_t)ncols, sizeof(Track));
    Track* rt = (Track*)calloc((size_t)nrows, sizeof(Track));
    for(int k = 0; k < ncols; k++) ct[k] = k < cols.n ? cols.t[k] : acols.t[(k - cols.n) % acols.n];
    for(int k = 0; k < nrows; k++) rt[k] = k < rows.n ? rows.t[k] : arows.t[(k - rows.n) % arows.n];
    if(cols.autofit && cols.autorep_from >= 0 && !measuring){
        for(int k = cols.autorep_from; k < cols.autorep_from + cols.autorep_len && k < ncols; k++){
            int used = 0; for(int i = 0; i < n; i++) if(pl[i].c <= k && k < pl[i].c + pl[i].cs) used = 1;
            if(!used){ ct[k].mint = ct[k].maxt = T_FIXED; ct[k].minv = ct[k].maxv = 0; }
        }
    }

    /* ---- 2) colunas */
    Size* csz = (Size*)calloc((size_t)ncols, sizeof(Size));
    init_sizes(csz, ct, ncols);
    for(int i = 0; i < n; i++){
        GridItem* f = &it[i];
        cb->measure(f, s, e);
        pl[i].mn = f->mn + f->ml + f->mr; pl[i].mx = f->mx + f->ml + f->mr;
        if(!f->text && f->n->cs->width.kind == L_VAL && f->n->cs->width.pct == 0){
            pl[i].mn = pl[i].mx = f->n->cs->width.px + f->ml + f->mr;
        }
        if(pl[i].cs == 1) size_single(csz, ct, pl[i].c, pl[i].mn, pl[i].mx);
    }
    for(int i = 0; i < n; i++) if(pl[i].cs > 1) size_span(csz, pl[i].c, pl[i].cs, gap_c, pl[i].mn);
    finish_sizes(csz, ncols, measuring ? BIG_GRID : cw, gap_c, s->justify == JC_START);
    i32* cx0 = (i32*)calloc((size_t)ncols + 1, sizeof(i32));
    i32 total_w = 0;
    for(int k = 0; k < ncols; k++) total_w += csz[k].base + (k ? gap_c : 0);
    /* justify-content: distribui a sobra horizontal */
    i32 off = 0, extra_gap = 0;
    if(!measuring && total_w < cw){
        i32 sp = cw - total_w;
        switch(s->justify){
        case JC_CENTER: off = sp / 2; break;
        case JC_END: off = sp; break;
        case JC_BETWEEN: extra_gap = ncols > 1 ? sp / (ncols - 1) : 0; break;
        case JC_AROUND: extra_gap = sp / ncols; off = extra_gap / 2; break;
        case JC_EVENLY: extra_gap = sp / (ncols + 1); off = extra_gap; break;
        default: break;
        }
    }
    {
        i32 x = off;
        for(int k = 0; k < ncols; k++){ cx0[k] = x; x += csz[k].base + gap_c + extra_gap; }
        cx0[ncols] = x - gap_c - extra_gap;
    }

    /* ---- 3) linhas: altura dos itens com a largura das colunas */
    Size* rsz = (Size*)calloc((size_t)nrows, sizeof(Size));
    init_sizes(rsz, rt, nrows);
    for(int i = 0; i < n; i++){
        GridItem* f = &it[i];
        i32 aw = cx0[pl[i].c + pl[i].cs - 1] + csz[pl[i].c + pl[i].cs - 1].base - cx0[pl[i].c];
        i32 w = cb->item_width(f, s, aw);
        pl[i].h = cb->layout_item(f, s, e, 0, 0, aw, w, -1, 1) + f->mt + f->mb;
        if(pl[i].rs == 1) size_single(rsz, rt, pl[i].r, pl[i].h, pl[i].h);
    }
    for(int i = 0; i < n; i++) if(pl[i].rs > 1) size_span(rsz, pl[i].r, pl[i].rs, gap_r, pl[i].h);
    finish_sizes(rsz, nrows, hdef >= 0 ? hdef : BIG_GRID, gap_r, hdef >= 0);
    i32* ry0 = (i32*)calloc((size_t)nrows + 1, sizeof(i32));
    { i32 y = 0; for(int k = 0; k < nrows; k++){ ry0[k] = y; y += rsz[k].base + gap_r; } ry0[nrows] = y - gap_r; }

    /* ---- 4) layout final em cada area */
    for(int i = 0; i < n; i++){
        GridItem* f = &it[i];
        int lc = pl[i].c + pl[i].cs - 1, lr = pl[i].r + pl[i].rs - 1;
        i32 ax = cx + cx0[pl[i].c], aw = cx0[lc] + csz[lc].base - cx0[pl[i].c];
        i32 ay = cy + ry0[pl[i].r], ah = ry0[lr] + rsz[lr].base - ry0[pl[i].r];
        u8 js = f->text ? AI_STRETCH : (f->n->cs->justify_self != 255 ? f->n->cs->justify_self : s->justify_items);
        u8 al = f->align != 255 ? f->align : s->align_items;
        i32 w = cb->item_width(f, s, aw);
        if(js != AI_STRETCH && !f->text && f->n->cs->width.kind != L_VAL){
            i32 fit = pl[i].mx - f->ml - f->mr; if(fit > aw - f->ml - f->mr) fit = aw - f->ml - f->mr;
            w = fit;
        }
        i32 x = ax;
        i32 ow = w + f->ml + f->mr;
        if(js == AI_CENTER) x += (aw - ow) / 2;
        else if(js == AI_END) x += aw - ow;
        i32 ih = pl[i].h - f->mt - f->mb;
        i32 fh = al == AI_STRETCH && !f->text && f->n->cs->height.kind != L_VAL ? ah - f->mt - f->mb : -1;
        i32 y = ay;
        if(al == AI_CENTER) y += (ah - ih - f->mt - f->mb) / 2;
        else if(al == AI_END) y += ah - ih - f->mt - f->mb;
        cb->layout_item(f, s, e, x, y, aw, w, fh, 0);
    }
    i32 height = ry0[nrows];
    if(*extent < cx0[ncols]) *extent = cx0[ncols];
    free(pl); free(ct); free(rt); free(csz); free(rsz); free(cx0); free(ry0); free(it);
    return height;
}
