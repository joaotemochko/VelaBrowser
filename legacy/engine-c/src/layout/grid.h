/* grid.h — interface entre o CSS Grid (grid.c) e o layout (layout.c). */
#ifndef VELA_GRID_H
#define VELA_GRID_H

#define BIG_GRID 100000         /* igual ao BIG de layout.c: largura "indefinida" */

/* item de flex/grid (compartilhado com layout.c) */
typedef struct {
    Node* n; int text;
    i32 basis, mn, mx, maxw, w, h, ml, mr, mt, mb;
    i32 grow, shrink;
    int ml_auto, mr_auto;
    u8 align;
    i32 order;
} FItem;
typedef FItem GridItem;

/* o que o grid pede ao layout */
typedef struct {
    int  (*collect)(Node* e, FItem** out, i32 cw);
    i32  (*res)(Len l, i32 base);
    void (*measure)(FItem* f, const Style* ps, Node* parent);                 /* f->mn, f->mx */
    i32  (*item_width)(FItem* f, const Style* ps, i32 area_w);               /* -1 = largura propria */
    /* layout do item na area; measure_only != 0: so calcula a altura */
    i32  (*layout_item)(FItem* f, const Style* ps, Node* parent, i32 x, i32 y, i32 area_w, i32 w, i32 fh, int measure_only);
} GridCb;

i32 grid_layout(Node* e, i32 cx, i32 cy, i32 cw, i32* extent, const GridCb* cb);
#endif
