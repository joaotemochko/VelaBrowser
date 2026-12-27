//! CSS: folhas de estilo, seletores, cascata e estilo computado (css.c).
//!
//! - Folhas sao analisadas uma vez; os blocos de declaracoes ficam crus e so
//!   sao analisados quando alguma regra casa (a maioria nunca casa).
//! - @media e avaliado contra a janela; @supports, @layer e @container
//!   entram como blocos normais.
//! - Cascata: origem (navegador < dicas de atributos < autor < style=""),
//!   !important, especificidade e ordem. Propriedades --custom com var().

pub mod cascade;
pub mod select;
pub mod values;

pub use cascade::{computed, style_doc};
pub use select::{css_match, css_query};
pub use values::parse_color;

use crate::util::{ieq_b, is_ws, istarts_b, lower};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

thread_local! {
    pub(crate) static VW: Cell<i32> = const { Cell::new(1024) };
    pub(crate) static VH: Cell<i32> = const { Cell::new(768) };
    /// muda a cada viewport novo: invalida os @media ja avaliados
    static MEDIA_GEN: Cell<u32> = const { Cell::new(1) };
}
pub fn vw() -> i32 {
    VW.with(|v| v.get())
}
pub fn vh() -> i32 {
    VH.with(|v| v.get())
}
pub fn set_viewport(w: i32, h: i32) {
    if vw() != w || vh() != h {
        MEDIA_GEN.with(|g| g.set(g.get().wrapping_add(1).max(1)));
    }
    VW.with(|v| v.set(w));
    VH.with(|v| v.set(h));
}

/// Condicoes @media de uma regra (todas as aninhadas). Avaliadas na cascata,
/// com o viewport do momento -- nao na leitura da folha: a folha costuma
/// chegar antes de se saber a largura, e a janela muda de tamanho.
#[derive(Debug)]
pub struct MediaCond {
    qs: Vec<String>,
    gen: Cell<u32>,
    ok: Cell<bool>,
}
impl MediaCond {
    pub fn ok(&self) -> bool {
        let g = MEDIA_GEN.with(|g| g.get());
        if self.gen.get() != g {
            self.ok.set(self.qs.iter().all(|q| media_ok(q)));
            self.gen.set(g);
        }
        self.ok.get()
    }
}

/// a consulta depende do viewport? (as que nao dependem sao resolvidas ja)
fn media_dynamic(q: &str) -> bool {
    let q = q.to_ascii_lowercase();
    q.contains("width") || q.contains("height") || q.contains("orientation") || q.contains("aspect")
}

// ------------------------------------------------------------- comprimentos
pub const L_AUTO: u8 = 0;
pub const L_VAL: u8 = 1;
pub const L_NONE: u8 = 2;
/// width: max-content / min-content / fit-content (resolvidos no layout)
pub const L_MAXC: u8 = 3;
pub const L_MINC: u8 = 4;
pub const L_FITC: u8 = 5;

/// Comprimento: px + pct% do bloco que contem (calc() vira essa soma).
/// `pct` em centesimos de %.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Len {
    pub px: i32,
    pub pct: i32,
    pub kind: u8,
    /// 0: px + pct; 1: min(px, pct); 2: max(px, pct) -- min()/max() que misturam % e px
    pub lim: u8,
}
impl Len {
    pub const AUTO: Len = Len { px: 0, pct: 0, kind: L_AUTO, lim: 0 };
    pub const NONE: Len = Len { px: 0, pct: 0, kind: L_NONE, lim: 0 };
    #[inline]
    pub const fn px(v: i32) -> Len {
        Len { px: v, pct: 0, kind: L_VAL, lim: 0 }
    }
    #[inline]
    pub fn res(&self, base: i32) -> i32 {
        let p = ((self.pct as i64 * base as i64) / 10000) as i32;
        match self.lim {
            1 => self.px.min(p),
            2 => self.px.max(p),
            _ => self.px + p,
        }
    }
    #[inline]
    pub fn is_val(&self) -> bool {
        self.kind == L_VAL
    }
}

pub const D_NONE: u8 = 0;
pub const D_INLINE: u8 = 1;
pub const D_BLOCK: u8 = 2;
pub const D_INLINE_BLOCK: u8 = 3;
pub const D_LIST_ITEM: u8 = 4;
pub const D_FLEX: u8 = 5;
pub const D_INLINE_FLEX: u8 = 6;
pub const D_GRID: u8 = 7;
pub const D_INLINE_GRID: u8 = 8;
pub const D_TABLE: u8 = 9;
pub const D_INLINE_TABLE: u8 = 10;
pub const D_ROW_GROUP: u8 = 11;
pub const D_ROW: u8 = 12;
pub const D_CELL: u8 = 13;
pub const D_CAPTION: u8 = 14;
pub const D_CONTENTS: u8 = 15;

pub const TA_LEFT: u8 = 0;
pub const TA_RIGHT: u8 = 1;
pub const TA_CENTER: u8 = 2;
pub const TA_JUSTIFY: u8 = 3;

pub const WS_NORMAL: u8 = 0;
pub const WS_NOWRAP: u8 = 1;
pub const WS_PRE: u8 = 2;
pub const WS_PRE_WRAP: u8 = 3;
pub const WS_PRE_LINE: u8 = 4;

pub const POS_STATIC: u8 = 0;
pub const POS_RELATIVE: u8 = 1;
pub const POS_ABSOLUTE: u8 = 2;
pub const POS_FIXED: u8 = 3;
pub const POS_STICKY: u8 = 4;

pub const LS_DISC: u8 = 0;
pub const LS_CIRCLE: u8 = 1;
pub const LS_SQUARE: u8 = 2;
pub const LS_DECIMAL: u8 = 3;
pub const LS_NONE: u8 = 4;
pub const LS_ALPHA: u8 = 5;
pub const LS_ROMAN: u8 = 6;

pub const JC_START: u8 = 0;
pub const JC_END: u8 = 1;
pub const JC_CENTER: u8 = 2;
pub const JC_BETWEEN: u8 = 3;
pub const JC_AROUND: u8 = 4;
pub const JC_EVENLY: u8 = 5;

pub const AI_STRETCH: u8 = 0;
pub const AI_START: u8 = 1;
pub const AI_END: u8 = 2;
pub const AI_CENTER: u8 = 3;
pub const AI_BASELINE: u8 = 4;

pub const VA_BASELINE: u8 = 0;
pub const VA_TOP: u8 = 1;
pub const VA_MIDDLE: u8 = 2;
pub const VA_BOTTOM: u8 = 3;
pub const VA_SUB: u8 = 4;
pub const VA_SUPER: u8 = 5;

/// familias embutidas; as fontes web (@font-face) vem depois
pub const FAM_SANS: u8 = 0;
pub const FAM_MONO: u8 = 1;
pub const FAM_SERIF: u8 = 2;
pub const FAM_ARIAL: u8 = 3;
pub const FAM_TIMES: u8 = 4;
pub const FAM_BUILTIN: u8 = 5;

pub type Str = Rc<str>;

/// Escopo de propriedades --custom: tabela propria + o escopo do pai.
#[derive(Debug, Default)]
pub struct VarScope {
    pub parent: Option<Rc<VarScope>>,
    /// valor None = ciclo (propriedade invalida)
    pub tab: HashMap<Str, Option<Str>>,
}

#[derive(Clone, Debug)]
pub struct Style {
    pub display: u8,
    pub position: u8,
    pub floating: u8,
    pub text_align: u8,
    pub white_space: u8,
    pub list_style: u8,
    pub bold: bool,
    pub italic: bool,
    pub mono: bool,
    pub underline: bool,
    pub strike: bool,
    pub upper: bool,
    pub lower: bool,
    pub capitalize: bool,
    pub fam: u8,
    pub ffb: u8,
    pub weight: u16,
    pub visibility: bool,
    pub overflow_hidden: bool,
    pub box_border: bool,
    pub flex_dir_col: bool,
    pub flex_wrap: bool,
    pub justify: u8,
    pub align_items: u8,
    pub align_self: u8,
    pub valign: u8,
    pub hidden_clip: bool,
    pub break_words: bool,
    pub ellipsis: bool,
    pub cursor_pointer: bool,
    pub masked: bool,
    pub font_size: i32,
    /// px; 0 = normal; negativo = fator x100
    pub line_height: i32,
    /// 0xAARRGGBB
    pub color: u32,
    /// alpha 0 = transparente
    pub bg: u32,
    pub bg_url: Option<Str>,
    pub bg_szk: u8,
    pub bg_rep: u8,
    pub mask_szk: u8,
    pub mask_rep: u8,
    pub bg_sw: Len,
    pub bg_sh: Len,
    pub bg_px: Len,
    pub bg_py: Len,
    pub mask_url: Option<Str>,
    pub bg_grad: Option<Str>,
    pub mask_sw: Len,
    pub mask_sh: Len,
    pub mask_px: Len,
    pub mask_py: Len,
    /// top right bottom left
    pub margin: [Len; 4],
    pub padding: [Len; 4],
    pub border_w: [i32; 4],
    pub border_c: [u32; 4],
    pub radius: i32,
    pub width: Len,
    pub height: Len,
    pub min_w: Len,
    pub max_w: Len,
    pub min_h: Len,
    pub max_h: Len,
    pub inset: [Len; 4],
    pub gap_row: Len,
    pub gap_col: Len,
    pub flex_basis: Len,
    pub tx: Len,
    pub ty: Len,
    /// x100
    pub flex_grow: i32,
    pub flex_shrink: i32,
    pub order: i32,
    pub z_index: i32,
    pub grid_cols: Option<Str>,
    pub grid_rows: Option<Str>,
    pub grid_areas: Option<Str>,
    pub grid_acols: Option<Str>,
    pub grid_arows: Option<Str>,
    pub grid_cs: Option<Str>,
    pub grid_ce: Option<Str>,
    pub grid_rs: Option<Str>,
    pub grid_re: Option<Str>,
    pub grid_area: Option<Str>,
    /// bit0 column, bit1 dense
    pub grid_flow: u8,
    pub justify_items: u8,
    /// 255 = auto
    pub justify_self: u8,
    /// aspect-ratio x1000 (0 = auto)
    pub aspect: u32,
    /// 0 fill, 1 cover, 2 contain, 3 none, 4 scale-down
    pub object_fit: u8,
    /// 0..255
    pub opacity: i32,
    pub indent: i32,
    /// em 1/64 px
    pub letter_spacing: i32,
    pub vars: Option<Rc<VarScope>>,
    /// ::before/::after: texto gerado (None = sem caixa)
    pub content: Option<Str>,
    /// 1 left, 2 right, 3 both
    pub clear: u8,
    /// bit0 display: flow-root, bit1 overflow != visible
    /// 1 flow-root; 2 overflow cria BFC; 4 veio de -webkit-box; 8 -webkit-box-orient: vertical
    pub flow_root: u8,
    /// -webkit-line-clamp (0 = sem corte)
    pub line_clamp: u8,
    /// text-align: -webkit-center (<center>, align=center): centraliza tambem os blocos filhos
    pub wk_center: bool,
}

pub const CUR_COLOR: u32 = 0x01020304;

impl Style {
    pub fn initial() -> Style {
        Style {
            display: D_INLINE,
            position: 0,
            floating: 0,
            text_align: 0,
            white_space: 0,
            list_style: 0,
            bold: false,
            italic: false,
            mono: false,
            underline: false,
            strike: false,
            upper: false,
            lower: false,
            capitalize: false,
            fam: values::FAM_DEFAULT,
            ffb: values::FAM_DEFAULT,
            weight: 400,
            visibility: true,
            overflow_hidden: false,
            box_border: false,
            flex_dir_col: false,
            flex_wrap: false,
            justify: 0,
            align_items: 0,
            align_self: 255,
            valign: 0,
            hidden_clip: false,
            break_words: false,
            ellipsis: false,
            cursor_pointer: false,
            masked: false,
            font_size: 16,
            line_height: 0,
            color: 0xFF000000,
            bg: 0,
            bg_url: None,
            bg_szk: 0,
            bg_rep: 3,
            mask_szk: 0,
            mask_rep: 3,
            bg_sw: Len::AUTO,
            bg_sh: Len::AUTO,
            bg_px: Len::px(0),
            bg_py: Len::px(0),
            mask_url: None,
            bg_grad: None,
            mask_sw: Len::AUTO,
            mask_sh: Len::AUTO,
            mask_px: Len::px(0),
            mask_py: Len::px(0),
            margin: [Len::px(0); 4],
            padding: [Len::px(0); 4],
            border_w: [0; 4],
            border_c: [CUR_COLOR; 4],
            radius: 0,
            width: Len::AUTO,
            height: Len::AUTO,
            min_w: Len::AUTO,
            max_w: Len::NONE,
            min_h: Len::AUTO,
            max_h: Len::NONE,
            inset: [Len::AUTO; 4],
            gap_row: Len::px(0),
            gap_col: Len::px(0),
            flex_basis: Len::AUTO,
            tx: Len::AUTO,
            ty: Len::AUTO,
            flex_grow: 0,
            flex_shrink: 100,
            order: 0,
            z_index: 0,
            grid_cols: None,
            grid_rows: None,
            grid_areas: None,
            grid_acols: None,
            grid_arows: None,
            grid_cs: None,
            grid_ce: None,
            grid_rs: None,
            grid_re: None,
            grid_area: None,
            grid_flow: 0,
            justify_items: 0,
            justify_self: 255,
            aspect: 0,
            object_fit: 0,
            opacity: 255,
            indent: 0,
            letter_spacing: 0,
            vars: None,
            content: None,
            clear: 0,
            flow_root: 0,
            line_clamp: 0,
            wk_center: false,
        }
    }
    /// Valor de uma propriedade --custom (herdada pelos escopos).
    pub fn var(&self, name: &str) -> Option<Str> {
        let mut sc = self.vars.as_ref();
        while let Some(s) = sc {
            if let Some(v) = s.tab.get(name) {
                return v.clone();
            }
            sc = s.parent.as_ref();
        }
        None
    }
}

thread_local! {
    static INITIAL: Rc<Style> = Rc::new(Style::initial());
}
pub fn initial_style() -> Rc<Style> {
    INITIAL.with(|s| s.clone())
}

// ------------------------------------------------------------ propriedades
macro_rules! props {
    ($($id:ident = $name:literal),* $(,)?) => {
        #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u16)]
        pub enum P { UNKNOWN, CUSTOM, $($id),* }
        /// em ordem alfabetica: busca binaria
        const PROP_NAMES: &[(&str, P)] = &[$(($name, P::$id)),*];
    };
}
props! {
    BOX_ORIENT = "-webkit-box-orient", WEBKIT_LINE_CLAMP = "-webkit-line-clamp",
    ALIGN_CONTENT = "align-content", ALIGN_ITEMS = "align-items", ALIGN_SELF = "align-self", ALL = "all", ASPECT_RATIO = "aspect-ratio",
    BACKGROUND = "background", BACKGROUND_COLOR = "background-color", BACKGROUND_IMAGE = "background-image",
    BACKGROUND_POSITION = "background-position", BACKGROUND_REPEAT = "background-repeat", BACKGROUND_SIZE = "background-size",
    BORDER = "border", BORDER_BOTTOM = "border-bottom", BORDER_BOTTOM_COLOR = "border-bottom-color", BORDER_BOTTOM_STYLE = "border-bottom-style",
    BORDER_BOTTOM_WIDTH = "border-bottom-width", BORDER_COLOR = "border-color", BORDER_LEFT = "border-left", BORDER_LEFT_COLOR = "border-left-color",
    BORDER_LEFT_STYLE = "border-left-style", BORDER_LEFT_WIDTH = "border-left-width", BORDER_RADIUS = "border-radius", BORDER_RIGHT = "border-right",
    BORDER_RIGHT_COLOR = "border-right-color", BORDER_RIGHT_STYLE = "border-right-style", BORDER_RIGHT_WIDTH = "border-right-width",
    BORDER_SPACING = "border-spacing", BORDER_STYLE = "border-style", BORDER_TOP = "border-top", BORDER_TOP_COLOR = "border-top-color",
    BORDER_TOP_STYLE = "border-top-style", BORDER_TOP_WIDTH = "border-top-width", BORDER_WIDTH = "border-width", BOTTOM = "bottom",
    BOX_SHADOW = "box-shadow", BOX_SIZING = "box-sizing", CLEAR = "clear", CLIP = "clip", CLIP_PATH = "clip-path", COLOR = "color",
    COLUMN_GAP = "column-gap", CONTENT = "content", CURSOR = "cursor", DISPLAY = "display", FLEX = "flex", FLEX_BASIS = "flex-basis",
    FLEX_DIRECTION = "flex-direction", FLEX_FLOW = "flex-flow", FLEX_GROW = "flex-grow", FLEX_SHRINK = "flex-shrink", FLEX_WRAP = "flex-wrap",
    FLOAT = "float", FONT = "font", FONT_FAMILY = "font-family", FONT_SIZE = "font-size", FONT_STYLE = "font-style", FONT_WEIGHT = "font-weight",
    GAP = "gap", GRID = "grid", GRID_AREA = "grid-area", GRID_AUTO_COLUMNS = "grid-auto-columns", GRID_AUTO_FLOW = "grid-auto-flow",
    GRID_AUTO_ROWS = "grid-auto-rows", GRID_COLUMN = "grid-column", GRID_COLUMN_END = "grid-column-end", GRID_COLUMN_START = "grid-column-start",
    GRID_ROW = "grid-row", GRID_ROW_END = "grid-row-end", GRID_ROW_START = "grid-row-start", GRID_TEMPLATE = "grid-template",
    GRID_TEMPLATE_AREAS = "grid-template-areas", GRID_TEMPLATE_COLUMNS = "grid-template-columns", GRID_TEMPLATE_ROWS = "grid-template-rows",
    HEIGHT = "height", INSET = "inset", JUSTIFY_CONTENT = "justify-content", JUSTIFY_ITEMS = "justify-items", JUSTIFY_SELF = "justify-self",
    LEFT = "left", LETTER_SPACING = "letter-spacing", LINE_CLAMP = "line-clamp", LINE_HEIGHT = "line-height", LIST_STYLE = "list-style", LIST_STYLE_IMAGE = "list-style-image",
    LIST_STYLE_TYPE = "list-style-type", MARGIN = "margin", MARGIN_BLOCK = "margin-block", MARGIN_BLOCK_END = "margin-block-end",
    MARGIN_BLOCK_START = "margin-block-start", MARGIN_BOTTOM = "margin-bottom", MARGIN_INLINE = "margin-inline",
    MARGIN_INLINE_END = "margin-inline-end", MARGIN_INLINE_START = "margin-inline-start", MARGIN_LEFT = "margin-left",
    MARGIN_RIGHT = "margin-right", MARGIN_TOP = "margin-top", MASK = "mask", MASK_IMAGE = "mask-image", MASK_POSITION = "mask-position",
    MASK_REPEAT = "mask-repeat", MASK_SIZE = "mask-size", MAX_HEIGHT = "max-height", MAX_WIDTH = "max-width", MIN_HEIGHT = "min-height",
    MIN_WIDTH = "min-width", OBJECT_FIT = "object-fit", OPACITY = "opacity", ORDER = "order", OVERFLOW = "overflow",
    OVERFLOW_CLIP_MARGIN = "overflow-clip-margin", OVERFLOW_WRAP = "overflow-wrap", OVERFLOW_X = "overflow-x", OVERFLOW_Y = "overflow-y",
    PADDING = "padding", PADDING_BLOCK = "padding-block", PADDING_BLOCK_END = "padding-block-end", PADDING_BLOCK_START = "padding-block-start",
    PADDING_BOTTOM = "padding-bottom", PADDING_INLINE = "padding-inline", PADDING_INLINE_END = "padding-inline-end",
    PADDING_INLINE_START = "padding-inline-start", PADDING_LEFT = "padding-left", PADDING_RIGHT = "padding-right", PADDING_TOP = "padding-top",
    PLACE_CONTENT = "place-content", PLACE_ITEMS = "place-items", PLACE_SELF = "place-self", POSITION = "position", RIGHT = "right",
    ROW_GAP = "row-gap", TEXT_ALIGN = "text-align", TEXT_DECORATION = "text-decoration", TEXT_DECORATION_COLOR = "text-decoration-color",
    TEXT_DECORATION_LINE = "text-decoration-line", TEXT_INDENT = "text-indent", TEXT_OVERFLOW = "text-overflow", TEXT_SHADOW = "text-shadow",
    TEXT_TRANSFORM = "text-transform", TOP = "top", TRANSFORM = "transform", TRANSLATE = "translate", VERTICAL_ALIGN = "vertical-align",
    VISIBILITY = "visibility", WHITE_SPACE = "white-space", WIDTH = "width", WORD_BREAK = "word-break", WORD_WRAP = "word-wrap", Z_INDEX = "z-index",
}

pub fn prop_id(s: &[u8]) -> P {
    if s.len() > 2 && s[0] == b'-' && s[1] == b'-' {
        return P::CUSTOM;
    }
    let s = if s.len() > 8 && istarts_b(s, "-webkit-mask") { &s[8..] } else { s };
    if s.len() >= 40 {
        return P::UNKNOWN;
    }
    let k: Vec<u8> = s.iter().map(|&c| lower(c)).collect();
    match PROP_NAMES.binary_search_by(|(n, _)| n.as_bytes().cmp(&k[..])) {
        Ok(i) => PROP_NAMES[i].1,
        Err(_) => P::UNKNOWN,
    }
}

// ------------------------------------------------------------------- folhas
#[derive(Clone, Debug)]
pub struct Decl {
    pub prop: P,
    pub important: bool,
    pub name: Option<Str>,
    pub val: Str,
}

/// URL da folha (para url() e @font-face), definida depois da analise.
#[derive(Debug, Default)]
pub struct SheetMeta {
    pub base: RefCell<Option<String>>,
}

#[derive(Debug)]
pub struct Block {
    pub src: String,
    pub decls: OnceCell<Vec<Decl>>,
    pub uses_attr: Cell<bool>,
    pub meta: Rc<SheetMeta>,
}
impl Block {
    pub fn decls(&self) -> &[Decl] {
        self.decls.get_or_init(|| {
            self.uses_attr.set(self.src.contains("attr("));
            parse_decls(&self.src)
        })
    }
}

#[derive(Debug)]
pub struct Rule {
    pub sel: select::Sel,
    pub spec: u32,
    pub order: Cell<u32>,
    pub origin: u8,
    pub b: Rc<Block>,
    pub anc: [u32; 4],
    pub nanc: u8,
    pub multi: Cell<bool>,
    pub media: Option<Rc<MediaCond>>,
}

#[derive(Debug)]
pub struct FFace {
    pub family: String,
    pub src: String,
    pub wlo: i32,
    pub whi: i32,
    pub italic: bool,
}

#[derive(Debug, Default)]
pub struct Sheet {
    pub rules: Vec<Rc<Rule>>,
    pub faces: Vec<FFace>,
    pub meta: Rc<SheetMeta>,
    pub faces_done: Cell<bool>,
}

impl Sheet {
    pub fn set_base(&self, url: &str) {
        *self.meta.base.borrow_mut() = Some(url.to_string());
    }
}

/// Tira os comentarios de um bloco de declaracoes (fora de strings).
fn strip_comments(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains("/*") {
        return std::borrow::Cow::Borrowed(s);
    }
    let b = s.as_bytes();
    let n = b.len();
    let mut o: Vec<u8> = Vec::with_capacity(n);
    let mut q = 0u8;
    let mut i = 0;
    while i < n {
        let c = b[i];
        if q != 0 {
            o.push(c);
            if c == b'\\' && i + 1 < n {
                i += 1;
                o.push(b[i]);
            } else if c == q {
                q = 0;
            }
            i += 1;
            continue;
        }
        if c == b'"' || c == b'\'' {
            q = c;
            o.push(c);
            i += 1;
            continue;
        }
        if c == b'/' && i + 1 < n && b[i + 1] == b'*' {
            i += 2;
            while i + 1 < n && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i += 2;
            o.push(b' ');
            continue;
        }
        o.push(c);
        i += 1;
    }
    std::borrow::Cow::Owned(String::from_utf8_lossy(&o).into_owned())
}

/// Fatia segura por bytes.
#[inline]
pub(crate) fn sub(s: &str, a: usize, b: usize) -> &str {
    s.get(a..b).unwrap_or("")
}

/// "a: b; c: d !important" -> Decl[]
pub fn parse_decls(src: &str) -> Vec<Decl> {
    let s = strip_comments(src);
    let s: &str = &s;
    let b = s.as_bytes();
    let n = b.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        while i < n && (is_ws(b[i]) || b[i] == b';') {
            i += 1;
        }
        let n0 = i;
        while i < n && b[i] != b':' && b[i] != b';' {
            i += 1;
        }
        if i >= n || b[i] != b':' {
            while i < n && b[i] != b';' {
                i += 1;
            }
            continue;
        }
        let mut n1 = i;
        while n1 > n0 && is_ws(b[n1 - 1]) {
            n1 -= 1;
        }
        i += 1;
        let mut v0 = i;
        let mut depth = 0i32;
        let mut q = 0u8;
        while i < n {
            let c = b[i];
            if q != 0 {
                if c == b'\\' {
                    i += 1;
                } else if c == q {
                    q = 0;
                }
            } else if c == b'"' || c == b'\'' {
                q = c;
            } else if c == b'(' || c == b'[' || c == b'{' {
                depth += 1;
            } else if c == b')' || c == b']' || c == b'}' {
                depth -= 1;
            } else if c == b';' && depth <= 0 {
                break;
            }
            i += 1;
        }
        let mut v1 = i.min(n);
        while v0 < v1 && is_ws(b[v0]) {
            v0 += 1;
        }
        while v1 > v0 && is_ws(b[v1 - 1]) {
            v1 -= 1;
        }
        let mut imp = false;
        let mut k = v1;
        while k > v0 + 1 {
            k -= 1;
            if b[k] == b'!' {
                if istarts_b(&b[k + 1..], "important") {
                    imp = true;
                    v1 = k;
                    while v1 > v0 && is_ws(b[v1 - 1]) {
                        v1 -= 1;
                    }
                }
                break;
            }
            if !b[k].is_ascii_alphabetic() && !is_ws(b[k]) {
                break;
            }
        }
        if n1 <= n0 {
            continue;
        }
        let pid = prop_id(&b[n0..n1]);
        if pid == P::UNKNOWN {
            continue;
        }
        out.push(Decl {
            prop: pid,
            important: imp,
            name: if pid == P::CUSTOM { Some(Rc::from(sub(s, n0, n1))) } else { None },
            val: Rc::from(sub(s, v0, v1)),
        });
    }
    out
}

/// Avanca ate o '}' que fecha o bloco aberto em s[i-1].
fn skip_block(s: &[u8], mut i: usize) -> usize {
    let n = s.len();
    let mut depth = 1;
    let mut q = 0u8;
    while i < n && depth > 0 {
        let c = s[i];
        if q != 0 {
            if c == b'\\' {
                i += 1;
            } else if c == q {
                q = 0;
            }
        } else if c == b'"' || c == b'\'' {
            q = c;
        } else if c == b'/' && i + 1 < n && s[i + 1] == b'*' {
            i += 2;
            while i + 1 < n && !(s[i] == b'*' && s[i + 1] == b'/') {
                i += 1;
            }
            i += 1;
        } else if c == b'{' {
            depth += 1;
        } else if c == b'}' {
            depth -= 1;
        }
        i += 1;
    }
    i.min(n)
}

// ---------------------------------------------------------------- @supports
fn supports_decl(s: &str) -> bool {
    let b = s.as_bytes();
    let c = match b.iter().position(|&x| x == b':') {
        Some(c) => c,
        None => return false,
    };
    let name = s[..c].trim();
    let pid = prop_id(name.as_bytes());
    if pid == P::UNKNOWN {
        return false;
    }
    let v = s[c + 1..].trim();
    if pid == P::DISPLAY {
        return values::display_of(v).is_some();
    }
    const NO: &[&str] = &[
        "anchor(",
        "round(",
        "mod(",
        "rem(",
        "sibling-",
        "if(",
        "attr(",
        "env(",
        "calc-size(",
        "subgrid",
        "masonry",
        "contrast-color(",
        "from ",
        "anchor-size(",
        "stretch",
        "-webkit-fill-available",
        "fit-content(",
    ];
    !NO.iter().any(|k| crate::util::icontains(v, k))
}

fn skip_parens(b: &[u8], mut i: usize) -> usize {
    let mut d = 0;
    while i < b.len() {
        if b[i] == b'(' {
            d += 1;
        } else if b[i] == b')' {
            d -= 1;
            if d == 0 {
                return i + 1;
            }
        }
        i += 1;
    }
    i
}

/// @supports / CSS.supports()
pub fn supports(s: &str) -> bool {
    let s = s.trim_matches(|c: char| c.is_ascii() && is_ws(c as u8));
    let b = s.as_bytes();
    let n = b.len();
    if n == 0 {
        return false;
    }
    if n > 3 && istarts_b(b, "not") && (is_ws(b[3]) || b[3] == b'(') {
        return !supports(&s[3..]);
    }
    let mut res: i32 = -1;
    let mut op = 0; // 1 and, 2 or
    let mut i = 0;
    while i < n {
        while i < n && is_ws(b[i]) {
            i += 1;
        }
        if i >= n {
            break;
        }
        let t0 = i;

        let val = if b[i] == b'(' {
            i = skip_parens(b, i);
            let inner = sub(s, t0 + 1, i.saturating_sub(1).max(t0 + 1));
            let it = inner.trim_start();
            if it.starts_with('(') || crate::util::istarts(it, "not") {
                supports(inner)
            } else {
                supports_decl(inner)
            }
        } else if istarts_b(&b[i..], "selector(") {
            i = skip_parens(b, i);
            !crate::util::icontains(sub(s, t0, i), ":has(")
        } else if istarts_b(&b[i..], "and") && i + 3 < n && is_ws(b[i + 3]) {
            op = 1;
            i += 3;
            continue;
        } else if istarts_b(&b[i..], "or") && i + 2 < n && is_ws(b[i + 2]) {
            op = 2;
            i += 2;
            continue;
        } else {
            while i < n && !is_ws(b[i]) && b[i] != b'(' {
                i += 1;
            }
            if i < n && b[i] == b'(' {
                i = skip_parens(b, i);
            }
            false
        };
        let v = val as i32;
        if res < 0 {
            res = v;
        } else if op == 2 {
            res = (res != 0 || v != 0) as i32;
        } else {
            res = (res != 0 && v != 0) as i32;
        }
    }
    res > 0
}

// --------------------------------------------------------------- @font-face
fn urange_has_latin(v: &str) -> bool {
    let b = v.as_bytes();
    let n = b.len();
    let mut i = 0;
    while i < n {
        while i < n && (is_ws(b[i]) || b[i] == b',') {
            i += 1;
        }
        if i + 2 >= n || lower(b[i]) != b'u' || b[i + 1] != b'+' {
            while i < n && b[i] != b',' {
                i += 1;
            }
            continue;
        }
        i += 2;
        let mut lo: u32 = 0;
        let mut wild: u32 = 0;
        while i < n && (b[i].is_ascii_hexdigit() || b[i] == b'?') {
            let c = lower(b[i]);
            lo = lo * 16 + if c == b'?' { 0 } else { (c as char).to_digit(16).unwrap_or(0) };
            if c == b'?' {
                wild = wild * 16 + 15;
            }
            i += 1;
        }
        let mut hi = lo + wild;
        if i < n && b[i] == b'-' {
            i += 1;
            hi = 0;
            while i < n && b[i].is_ascii_hexdigit() {
                hi = hi * 16 + (b[i] as char).to_digit(16).unwrap_or(0);
                i += 1;
            }
        }
        if lo <= 0x61 && hi >= 0x61 {
            return true;
        }
    }
    false
}

fn font_face_rule(sh: &mut Sheet, src: &str) {
    let s = strip_comments(src);
    let mut family = None;
    let mut fsrc = None;
    let (mut wlo, mut whi, mut italic, mut latin) = (400, 400, false, true);
    for d in parse_raw_pairs(&s) {
        let (nm, v) = (d.0.as_str(), d.1.as_str());
        if nm.eq_ignore_ascii_case("font-family") {
            let t: String = v.chars().filter(|&c| c != '"' && c != '\'').collect::<String>().to_lowercase();
            family = Some(t.trim().chars().take(63).collect::<String>());
        } else if nm.eq_ignore_ascii_case("src") {
            fsrc = Some(v.to_string());
        } else if nm.eq_ignore_ascii_case("font-weight") {
            if crate::util::istarts(v, "bold") {
                wlo = 700;
                whi = 700;
            } else if v.as_bytes().first().is_some_and(|c| (b'1'..=b'9').contains(c)) {
                wlo = crate::util::atoi(v);
                whi = wlo;
                let mut parts = v.split_whitespace();
                parts.next();
                if let Some(p2) = parts.next() {
                    if p2.as_bytes().first().is_some_and(|c| (b'1'..=b'9').contains(c)) {
                        whi = crate::util::atoi(p2);
                    }
                }
            }
        } else if nm.eq_ignore_ascii_case("font-style") {
            italic = crate::util::istarts(v, "italic") || crate::util::istarts(v, "oblique");
        } else if nm.eq_ignore_ascii_case("unicode-range") {
            latin = urange_has_latin(v);
        }
    }
    if let (Some(family), Some(src)) = (family, fsrc) {
        if latin && !family.is_empty() {
            sh.faces.push(FFace { family, src, wlo, whi, italic });
        }
    }
}

/// "nome: valor; ..." sem validar o nome (para @font-face).
fn parse_raw_pairs(s: &str) -> Vec<(String, String)> {
    let b = s.as_bytes();
    let n = b.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        while i < n && (is_ws(b[i]) || b[i] == b';') {
            i += 1;
        }
        let n0 = i;
        while i < n && b[i] != b':' && b[i] != b';' {
            i += 1;
        }
        if i >= n || b[i] != b':' {
            continue;
        }
        let n1 = i;
        i += 1;
        let v0 = i;
        let mut q = 0u8;
        let mut depth = 0;
        while i < n {
            let c = b[i];
            if q != 0 {
                if c == q {
                    q = 0;
                }
            } else if c == b'"' || c == b'\'' {
                q = c;
            } else if c == b'(' {
                depth += 1;
            } else if c == b')' {
                depth -= 1;
            } else if c == b';' && depth == 0 {
                break;
            }
            i += 1;
        }
        out.push((sub(s, n0, n1).trim().to_string(), sub(s, v0, i).trim().to_string()));
    }
    out
}

/// Escolhe a melhor url() do src (woff2 > woff > ttf/otf) e registra.
pub(crate) fn register_faces(sh: &Sheet, doc_url: &str) {
    sh.faces_done.set(true);
    let base = sh.meta.base.borrow().clone().unwrap_or_else(|| doc_url.to_string());
    for f in &sh.faces {
        let p = f.src.as_str();
        let mut best = String::new();
        let mut bscore = -1;
        let mut pos = 0;
        while let Some(u) = p[pos..].find("url(") {
            let mut k = pos + u + 4;
            let pb = p.as_bytes();
            while k < pb.len() && is_ws(pb[k]) {
                k += 1;
            }
            let q = if k < pb.len() && (pb[k] == b'"' || pb[k] == b'\'') {
                k += 1;
                pb[k - 1]
            } else {
                0
            };
            let u0 = k;
            while k < pb.len() && (if q != 0 { pb[k] != q } else { pb[k] != b')' && !is_ws(pb[k]) }) {
                k += 1;
            }
            let url = sub(p, u0, k);
            pos = k;
            let rest = &p[k..];
            let next = rest.find("url(");
            let fmt = rest.find("format(").filter(|&f| next.is_none_or(|n| f < n));
            let sc = match fmt {
                Some(fpos) => {
                    let ft = &rest[fpos + 7..];
                    let ft = ft.trim_start_matches(['"', '\'']);
                    if crate::util::istarts(ft, "woff2") {
                        4
                    } else if crate::util::istarts(ft, "woff") {
                        3
                    } else if crate::util::istarts(ft, "truetype") || crate::util::istarts(ft, "opentype") {
                        2
                    } else {
                        -1
                    }
                }
                None => {
                    if crate::util::icontains(url, ".woff2") {
                        4
                    } else if crate::util::icontains(url, ".eot") {
                        -1
                    } else {
                        1
                    }
                }
            };
            if sc > bscore && !url.is_empty() && url.len() < crate::url::URLMAX {
                let abs = if crate::util::istarts(url, "data:") { Some(url.to_string()) } else { crate::url::resolve(&base, url) };
                if let Some(a) = abs {
                    best = a;
                    bscore = sc;
                }
            }
        }
        if !best.is_empty() && bscore > 0 {
            crate::text::font::face_add(&f.family, &best, f.wlo, f.whi, f.italic);
        }
    }
}

fn parse_rules(sh: &mut Sheet, s: &str, origin: u8, media: Option<&Rc<MediaCond>>) {
    let b = s.as_bytes();
    let n = b.len();
    let mut i = 0;
    while i < n {
        while i < n && (is_ws(b[i]) || b[i] == b';' || b[i] == b'}') {
            i += 1;
        }
        if i + 1 < n && b[i] == b'/' && b[i + 1] == b'*' {
            i += 2;
            while i + 1 < n && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i += 2;
            continue;
        }
        if i + 3 < n && &b[i..i + 4] == b"<!--" {
            i += 4;
            continue;
        }
        if i + 2 < n && &b[i..i + 3] == b"-->" {
            i += 3;
            continue;
        }
        if i >= n {
            break;
        }
        // preludio ate '{' ou ';'
        let p0 = i;
        let mut q = 0u8;
        let mut paren = 0i32;
        while i < n {
            let c = b[i];
            if q != 0 {
                if c == b'\\' {
                    i += 1;
                } else if c == q {
                    q = 0;
                }
            } else if c == b'"' || c == b'\'' {
                q = c;
            } else if c == b'(' {
                paren += 1;
            } else if c == b')' {
                paren -= 1;
            } else if c == b'/' && i + 1 < n && b[i + 1] == b'*' {
                i += 2;
                while i + 1 < n && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i += 1;
            } else if paren <= 0 && (c == b'{' || c == b';') {
                break;
            }
            i += 1;
        }
        let p1 = i.min(n);
        if i >= n {
            break;
        }
        if b[p0] == b'@' {
            if b[i] == b';' {
                i += 1;
                continue; // @import, @charset
            }
            let b0 = i + 1;
            let b1 = skip_block(b, b0);
            i = b1;
            let at = &b[p0 + 1..];
            let body = sub(s, b0, b1.saturating_sub(1).max(b0));
            if istarts_b(at, "media") {
                let qy = sub(s, p0 + 6, p1).trim();
                if !media_dynamic(qy) {
                    // print, prefers-color-scheme...: fixo, resolve agora
                    if media_ok(qy) {
                        parse_rules(sh, body, origin, media);
                    }
                } else {
                    let mut qs = media.map(|m| m.qs.clone()).unwrap_or_default();
                    qs.push(qy.to_string());
                    let m = Rc::new(MediaCond { qs, gen: Cell::new(0), ok: Cell::new(false) });
                    parse_rules(sh, body, origin, Some(&m));
                }
            } else if istarts_b(at, "supports") {
                if supports(sub(s, (p0 + 9).min(p1), p1)) {
                    parse_rules(sh, body, origin, media);
                }
            } else if istarts_b(at, "font-face") {
                font_face_rule(sh, body);
            } else if istarts_b(at, "layer")
                || istarts_b(at, "container")
                || istarts_b(at, "scope")
                || istarts_b(at, "document")
                || istarts_b(at, "-moz-document")
            {
                parse_rules(sh, body, origin, media);
            }
            continue;
        }
        if b[i] == b';' {
            i += 1;
            continue;
        }
        let b0 = i + 1;
        let b1 = skip_block(b, b0);
        i = b1;
        let list = select::parse_selectors(sub(s, p0, p1));
        if list.is_empty() {
            continue;
        }
        let body = sub(s, b0, b1.saturating_sub(1).max(b0));
        if body.bytes().all(is_ws) {
            continue;
        }
        let blk = Rc::new(Block { src: body.to_string(), decls: OnceCell::new(), uses_attr: Cell::new(false), meta: sh.meta.clone() });
        for sl in list {
            let spec = sl.spec;
            let (anc, nanc) = cascade::rule_ancestors(&sl);
            sh.rules.push(Rc::new(Rule {
                sel: sl,
                spec,
                order: Cell::new(0),
                origin,
                b: blk.clone(),
                anc,
                nanc,
                multi: Cell::new(false),
                media: media.cloned(),
            }));
        }
    }
}

/// Analisa uma folha. origin: 0 navegador, 1 autor.
pub fn parse_sheet(src: &str, origin: u8) -> Sheet {
    let mut sh = Sheet::default();
    parse_rules(&mut sh, src, origin, None);
    sh
}

// ------------------------------------------------------------------- @media
/// "1119.98px", "40.5em", "64rem" -> px (fracoes contam: max-width: 1119.98px)
fn media_len(v: &str) -> f64 {
    let v = v.trim();
    let end = v.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+')).unwrap_or(v.len());
    let n: f64 = v[..end].parse().unwrap_or(0.0);
    let unit = v[end..].trim();
    if unit.starts_with("em") || unit.starts_with("rem") {
        n * 16.0
    } else {
        n
    }
}
/// Sintaxe de intervalo: "width >= 600px", "400px <= width < 700px".
fn media_range(f: &str) -> bool {
    let b = f.as_bytes();
    let mut opd: Vec<String> = Vec::new();
    let mut ops: Vec<String> = Vec::new();
    let mut p = 0;
    while p < b.len() && opd.len() < 3 {
        while p < b.len() && is_ws(b[p]) {
            p += 1;
        }
        let mut k = String::new();
        while p < b.len() && b[p] != b'<' && b[p] != b'>' && b[p] != b'=' {
            if !is_ws(b[p]) && k.len() < 47 {
                k.push(b[p] as char);
            }
            p += 1;
        }
        opd.push(k);
        if p >= b.len() || ops.len() == 2 {
            break;
        }
        let mut o = String::new();
        while p < b.len() && (b[p] == b'<' || b[p] == b'>' || b[p] == b'=') && o.len() < 2 {
            o.push(b[p] as char);
            p += 1;
        }
        ops.push(o);
    }
    if ops.is_empty() || opd.len() != ops.len() + 1 {
        return false;
    }
    let mut res = true;
    for i in 0..ops.len() {
        let (a, bb) = (&opd[i], &opd[i + 1]);
        let dim_left = a == "width" || a == "height";
        let feat = if dim_left { a } else { bb };
        let val = if dim_left { bb } else { a };
        let dim = if feat == "height" { vh() } else { vw() } as f64;
        let v = media_len(val);
        let op = ops[i].as_bytes();
        let (mut lt, mut gt) = (op[0] == b'<', op[0] == b'>');
        let eq = op[0] == b'=' || op.get(1) == Some(&b'=');
        if !dim_left {
            std::mem::swap(&mut lt, &mut gt);
        }
        let r = if lt {
            if eq {
                dim <= v
            } else {
                dim < v
            }
        } else if gt {
            if eq {
                dim >= v
            } else {
                dim > v
            }
        } else {
            dim == v
        };
        if !r {
            res = false;
        }
    }
    res
}

fn media_one(s: &str) -> bool {
    let b = s.as_bytes();
    let n = b.len();
    let (mut neg, mut ok) = (false, true);
    let mut i = 0;
    while i < n {
        while i < n && is_ws(b[i]) {
            i += 1;
        }
        if i >= n {
            break;
        }
        if b[i] == b'(' {
            let mut j = i + 1;
            let mut depth = 1;
            while j < n && depth > 0 {
                if b[j] == b'(' {
                    depth += 1;
                } else if b[j] == b')' {
                    depth -= 1;
                }
                j += 1;
            }
            let f = sub(s, i + 1, j.saturating_sub(1).max(i + 1)).to_ascii_lowercase();
            let f = crate::util::prefix_bytes(&f, 127).to_string();
            let colon = f.find(':');
            let has_op = f.bytes().any(|c| c == b'<' || c == b'>' || (c == b'=' && colon.is_none()));
            let res = if let Some(c) = colon {
                let name = f[..c].trim();
                let v = f[c + 1..].trim();
                let px = media_len(v);
                let (w, h) = (vw() as f64, vh() as f64);
                match name {
                    "min-width" => w >= px,
                    "max-width" => w <= px,
                    "width" => w == px,
                    "min-height" => h >= px,
                    "max-height" => h <= px,
                    "orientation" => {
                        if v.starts_with("landscape") {
                            w >= h
                        } else {
                            w < h
                        }
                    }
                    "prefers-color-scheme" => v.starts_with("light"),
                    "prefers-reduced-motion" => v.starts_with("reduce"),
                    "hover" | "any-hover" => v.starts_with("hover"),
                    "pointer" | "any-pointer" => v.starts_with("fine"),
                    "scripting" => v.starts_with("enabled"),
                    "display-mode" => v.starts_with("browser"),
                    _ if name.contains("device-pixel-ratio") || name.contains("resolution") => {
                        name.starts_with("max") || crate::util::atoi(v) <= 1
                    }
                    _ => false,
                }
            } else if has_op {
                media_range(&f)
            } else {
                let name = f.trim();
                name == "color" || name == "hover" || name == "grid"
            };
            if !res {
                ok = false;
            }
            i = j;
            continue;
        }
        let mut j = i;
        while j < n && !is_ws(b[j]) && b[j] != b'(' {
            j += 1;
        }
        let w = &b[i..j];
        if ieq_b(w, "not") {
            neg = true;
        } else if ieq_b(w, "only") || ieq_b(w, "and") || ieq_b(w, "screen") || ieq_b(w, "all") {
        } else {
            ok = false; // print, speech...
        }
        i = j;
    }
    if neg {
        !ok
    } else {
        ok
    }
}

pub fn media_ok(q: &str) -> bool {
    let b = q.as_bytes();
    let n = b.len();
    let mut i = 0;
    while i < n && is_ws(b[i]) {
        i += 1;
    }
    if i >= n {
        return true;
    }
    let mut any = false;
    while i < n {
        let mut j = i;
        let mut depth = 0;
        while j < n && !(b[j] == b',' && depth == 0) {
            if b[j] == b'(' {
                depth += 1;
            } else if b[j] == b')' {
                depth -= 1;
            }
            j += 1;
        }
        if media_one(sub(q, i, j)) {
            any = true;
        }
        i = j + 1;
    }
    any
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decls_and_props() {
        let d = parse_decls("color: red; /* x */ margin : 0 auto !important; --a: 1px; bogus: 3; background:url('a;b.png')");
        assert_eq!(d.len(), 4);
        assert_eq!(d[0].prop, P::COLOR);
        assert!(d[1].important);
        assert_eq!(&*d[1].val, "0 auto");
        assert_eq!(d[2].prop, P::CUSTOM);
        assert_eq!(&*d[3].val, "url('a;b.png')");
        assert_eq!(prop_id(b"-webkit-mask-image"), P::MASK_IMAGE);
        assert_eq!(prop_id(b"Z-INDEX"), P::Z_INDEX);
    }
    #[test]
    fn media_and_supports() {
        set_viewport(1000, 700);
        assert!(media_ok("screen and (min-width: 600px)"));
        assert!(!media_ok("print"));
        assert!(media_ok("(width >= 40em)"));
        assert!(!media_ok("(400px <= width < 700px)"));
        assert!(supports("(display: grid) and (not (display: bogus))"));
        assert!(!supports("(width: anchor-size(width))"));
        assert!(!media_ok("(max-width: 999.98px)"));
        assert!(media_ok("(min-width: 62.5em)"));
        let sh = parse_sheet("@media print{u{color:red}} @media (max-width: 10px){a{color:red}} b, i{color:blue} @font-face{font-family:'X';src:url(x.woff2)}", 1);
        // print sai na leitura; a de largura fica e e avaliada na cascata
        assert_eq!(sh.rules.len(), 3);
        assert_eq!(sh.faces.len(), 1);
        let m = sh.rules[0].media.as_ref().expect("media");
        assert!(!m.ok());
        set_viewport(8, 700);
        assert!(m.ok(), "reavaliada quando o viewport muda");
        set_viewport(1000, 700);
        assert!(!m.ok());
        // aninhadas: todas precisam valer
        let sh = parse_sheet("@media (min-width: 500px){@media (max-width: 900px){a{color:red}}}", 1);
        assert!(!sh.rules[0].media.as_ref().unwrap().ok());
        set_viewport(800, 700);
        assert!(sh.rules[0].media.as_ref().unwrap().ok());
    }
}
