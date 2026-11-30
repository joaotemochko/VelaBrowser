/* host_gfx.c — primitivas de desenho da interface (as do toolkit do
 * Pulsar): retangulos arredondados, circulos e linhas com antisserrilhado
 * por campo de distancia, e o texto da UI com as fontes do proprio motor. */
#include "vela.h"
#include <math.h>

UiFont FONT_UI = { 15, 400 }, FONT_SMALL = { 12, 400 }, FONT_TITLE = { 26, 600 };

void fb_set_clip(Fb* fb, Rect r){ fb->clip = rect_and(r, rect(0, 0, fb->w, fb->h)); }

void fb_fill(Fb* fb, Rect r, u32 rgb){
    r = rect_and(r, fb->clip);
    for(i32 y = r.y; y < r.y + r.h; y++){
        u32* row = fb->base + (i64)y * fb->stride;
        for(i32 x = r.x; x < r.x + r.w; x++) row[x] = rgb & 0xFFFFFF;
    }
}

void fb_fill_a(Fb* fb, Rect r, u32 rgb, u32 alpha){
    if(alpha >= 255){ fb_fill(fb, r, rgb); return; }
    if(!alpha) return;
    r = rect_and(r, fb->clip);
    for(i32 y = r.y; y < r.y + r.h; y++){
        u32* row = fb->base + (i64)y * fb->stride;
        for(i32 x = r.x; x < r.x + r.w; x++) row[x] = mix(row[x], rgb, alpha);
    }
}

void fb_hline(Fb* fb, i32 x, i32 y, i32 w, u32 rgb, u32 alpha){ fb_fill_a(fb, rect(x, y, w, 1), rgb, alpha); }

/* pinta `box` com cobertura dada pela funcao de distancia (negativa dentro) */
typedef float (*Sdf)(const void* p, float x, float y);
static void sdf_paint(Fb* fb, Rect box, Sdf f, const void* p, u32 rgb, u32 alpha, float band){
    Rect r = rect_and(box, fb->clip);
    for(i32 y = r.y; y < r.y + r.h; y++){
        u32* row = fb->base + (i64)y * fb->stride;
        for(i32 x = r.x; x < r.x + r.w; x++){
            float d = f(p, (float)x + 0.5f, (float)y + 0.5f);
            float c = band > 0 ? (fminf(fmaxf(0.5f - d, 0.f), 1.f) - fminf(fmaxf(0.5f - (d + band), 0.f), 1.f))
                               : fminf(fmaxf(0.5f - d, 0.f), 1.f);
            if(c <= 0.f) continue;
            row[x] = mix(row[x], rgb, (u32)(c * (float)alpha + 0.5f));
        }
    }
}

typedef struct { float cx, cy, hx, hy, r; } RR;
static float sdf_rr(const void* p, float x, float y){
    const RR* q = (const RR*)p;
    float dx = fabsf(x - q->cx) - q->hx + q->r, dy = fabsf(y - q->cy) - q->hy + q->r;
    float ox = fmaxf(dx, 0.f), oy = fmaxf(dy, 0.f);
    return sqrtf(ox * ox + oy * oy) + fminf(fmaxf(dx, dy), 0.f) - q->r;
}
static RR rr_of(Rect r, i32 radius){
    i32 m = (r.w < r.h ? r.w : r.h) / 2;
    if(radius > m) radius = m;
    if(radius < 0) radius = 0;
    RR q = { r.x + r.w / 2.f, r.y + r.h / 2.f, r.w / 2.f, r.h / 2.f, (float)radius };
    return q;
}
void fb_round_rect_a(Fb* fb, Rect r, i32 radius, u32 rgb, u32 alpha){
    if(radius <= 0){ fb_fill_a(fb, r, rgb, alpha); return; }
    RR q = rr_of(r, radius);
    sdf_paint(fb, r, sdf_rr, &q, rgb, alpha, 0);
}
void fb_round_rect(Fb* fb, Rect r, i32 radius, u32 rgb){ fb_round_rect_a(fb, r, radius, rgb, 255); }
void fb_round_border(Fb* fb, Rect r, i32 radius, u32 rgb, u32 alpha){
    RR q = rr_of(r, radius);
    sdf_paint(fb, r, sdf_rr, &q, rgb, alpha, 1.f);
}

typedef struct { float cx, cy, r; } Circ;
static float sdf_circ(const void* p, float x, float y){
    const Circ* c = (const Circ*)p;
    return sqrtf((x - c->cx) * (x - c->cx) + (y - c->cy) * (y - c->cy)) - c->r;
}
void fb_disc(Fb* fb, i32 cx, i32 cy, i32 radius, u32 rgb, u32 alpha){
    Circ c = { cx + 0.5f, cy + 0.5f, (float)radius };
    sdf_paint(fb, rect(cx - radius - 1, cy - radius - 1, 2 * radius + 3, 2 * radius + 3), sdf_circ, &c, rgb, alpha, 0);
}
void fb_ring(Fb* fb, i32 cx, i32 cy, i32 radius, i32 thick, u32 rgb, u32 alpha){
    Circ c = { cx + 0.5f, cy + 0.5f, (float)radius };
    sdf_paint(fb, rect(cx - radius - 1, cy - radius - 1, 2 * radius + 3, 2 * radius + 3), sdf_circ, &c, rgb, alpha, (float)thick);
}

typedef struct { float ax, ay, bx, by, hw; } Seg;
static float sdf_seg(const void* p, float x, float y){
    const Seg* s = (const Seg*)p;
    float px = x - s->ax, py = y - s->ay, dx = s->bx - s->ax, dy = s->by - s->ay;
    float l2 = dx * dx + dy * dy;
    float t = l2 > 0 ? fminf(fmaxf((px * dx + py * dy) / l2, 0.f), 1.f) : 0.f;
    float ex = px - dx * t, ey = py - dy * t;
    return sqrtf(ex * ex + ey * ey) - s->hw;
}
void fb_line(Fb* fb, i32 x0, i32 y0, i32 x1, i32 y1, i32 width, u32 rgb, u32 alpha){
    Seg s = { x0 + 0.5f, y0 + 0.5f, x1 + 0.5f, y1 + 0.5f, width / 2.f };
    i32 m = width + 2;
    i32 lx = (x0 < x1 ? x0 : x1) - m, ly = (y0 < y1 ? y0 : y1) - m;
    i32 hx = (x0 > x1 ? x0 : x1) + m, hy = (y0 > y1 ? y0 : y1) + m;
    sdf_paint(fb, rect(lx, ly, hx - lx, hy - ly), sdf_seg, &s, rgb, alpha, 0);
}

/* ------------------------------------------------------------- texto */
static FontInst* ui_font(const UiFont* f){ return font_get(FAM_SANS, FAM_SANS, f->weight, 0, f->px); }
i32 text_width_n(const UiFont* f, const char* s, int n){ return font_width(ui_font(f), s, n); }
i32 text_width(const UiFont* f, const char* s){ return text_width_n(f, s, (int)strlen(s)); }
void text_draw(Fb* fb, const UiFont* f, i32 x, i32 y, const char* s, u32 rgb){
    FontInst* fi = ui_font(f);
    /* `y` e o topo da linha; centraliza a altura do texto numa linha de 1.25 em */
    i32 lh = f->px * 5 / 4, th = font_ascent(fi) + font_descent(fi);
    font_draw(fb, fi, x, y + (lh - th) / 2 + font_ascent(fi), s, (int)strlen(s), 0xFF000000u | rgb, 0);
}
void text_center(Fb* fb, const UiFont* f, Rect r, const char* s, u32 rgb){
    FontInst* fi = ui_font(f);
    i32 w = font_width(fi, s, (int)strlen(s));
    i32 th = font_ascent(fi) + font_descent(fi);
    font_draw(fb, fi, r.x + (r.w - w) / 2, r.y + (r.h - th) / 2 + font_ascent(fi), s, (int)strlen(s), 0xFF000000u | rgb, 0);
}
void ui_button(Fb* fb, Rect r, const char* label, const Theme* th, int primary, int hover){
    u32 bg = primary ? (hover ? 0x1668D8 : th->accent) : (hover ? th->hover : th->field_bg);
    fb_round_rect(fb, r, 9, bg);
    if(!primary) fb_round_border(fb, r, 9, th->ctrl_border, 255);
    UiFont bold = FONT_UI; bold.weight = 600;
    text_center(fb, &bold, r, label, primary ? 0xFFFFFF : th->text);
}

int utf8_encode(u32 cp, char* o){
    if(cp < 0x80){ o[0] = (char)cp; return 1; }
    if(cp < 0x800){ o[0] = (char)(0xC0 | (cp >> 6)); o[1] = (char)(0x80 | (cp & 63)); return 2; }
    if(cp < 0x10000){ o[0] = (char)(0xE0 | (cp >> 12)); o[1] = (char)(0x80 | ((cp >> 6) & 63)); o[2] = (char)(0x80 | (cp & 63)); return 3; }
    o[0] = (char)(0xF0 | (cp >> 18)); o[1] = (char)(0x80 | ((cp >> 12) & 63)); o[2] = (char)(0x80 | ((cp >> 6) & 63)); o[3] = (char)(0x80 | (cp & 63));
    return 4;
}
