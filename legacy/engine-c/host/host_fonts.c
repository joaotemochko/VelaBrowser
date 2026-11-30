/* host_fonts.c — as 19 fontes "embutidas" do motor vem das fontes do sistema.
 *
 * Ordem (igual a BUILTIN de font.c):
 *   0-3  sans R/B/I/BI       4-5 mono R/B      6 simbolos
 *   7-10 serif R/B/I/BI      11-14 metricas de Arial   15-18 metricas de Times
 * Cada posicao tem uma lista de candidatos; a primeira que existir vence.
 * Faltando alguma, usa a sans regular (o texto aparece, so sem o estilo). */
#include "pulsar.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#include <windows.h>
static const char* const CAND[19][4] = {
    { "segoeui.ttf", "arial.ttf" }, { "segoeuib.ttf", "arialbd.ttf" }, { "segoeuii.ttf", "ariali.ttf" }, { "segoeuiz.ttf", "arialbi.ttf" },
    { "consola.ttf", "cour.ttf" }, { "consolab.ttf", "courbd.ttf" }, { "seguisym.ttf", "segmdl2.ttf" },
    { "georgia.ttf", "times.ttf" }, { "georgiab.ttf", "timesbd.ttf" }, { "georgiai.ttf", "timesi.ttf" }, { "georgiaz.ttf", "timesbi.ttf" },
    { "arial.ttf" }, { "arialbd.ttf" }, { "ariali.ttf" }, { "arialbi.ttf" },
    { "times.ttf" }, { "timesbd.ttf" }, { "timesi.ttf" }, { "timesbi.ttf" },
};
static int font_path(const char* name, char* out, size_t cap){
    char win[MAX_PATH];
    if(!GetWindowsDirectoryA(win, sizeof win)) return 0;
    snprintf(out, cap, "%s\\Fonts\\%s", win, name);
    if(GetFileAttributesA(out) != INVALID_FILE_ATTRIBUTES) return 1;
    /* fontes instaladas so para o usuario */
    const char* la = getenv("LOCALAPPDATA");
    if(la){ snprintf(out, cap, "%s\\Microsoft\\Windows\\Fonts\\%s", la, name); if(GetFileAttributesA(out) != INVALID_FILE_ATTRIBUTES) return 1; }
    return 0;
}
#else
#include <dirent.h>
#include <sys/stat.h>
static const char* const CAND[19][4] = {
    { "NotoSans-Regular.ttf", "DejaVuSans.ttf", "LiberationSans-Regular.ttf" },
    { "NotoSans-Bold.ttf", "DejaVuSans-Bold.ttf", "LiberationSans-Bold.ttf" },
    { "NotoSans-Italic.ttf", "DejaVuSans-Oblique.ttf", "LiberationSans-Italic.ttf" },
    { "NotoSans-BoldItalic.ttf", "DejaVuSans-BoldOblique.ttf", "LiberationSans-BoldItalic.ttf" },
    { "NotoSansMono-Regular.ttf", "DejaVuSansMono.ttf", "LiberationMono-Regular.ttf" },
    { "NotoSansMono-Bold.ttf", "DejaVuSansMono-Bold.ttf", "LiberationMono-Bold.ttf" },
    { "DejaVuSans.ttf", "NotoSansSymbols-Regular.ttf", "NotoSansSymbols2-Regular.ttf" },
    { "NotoSerif-Regular.ttf", "DejaVuSerif.ttf", "LiberationSerif-Regular.ttf" },
    { "NotoSerif-Bold.ttf", "DejaVuSerif-Bold.ttf", "LiberationSerif-Bold.ttf" },
    { "NotoSerif-Italic.ttf", "DejaVuSerif-Italic.ttf", "LiberationSerif-Italic.ttf" },
    { "NotoSerif-BoldItalic.ttf", "DejaVuSerif-BoldItalic.ttf", "LiberationSerif-BoldItalic.ttf" },
    { "LiberationSans-Regular.ttf", "Arimo-Regular.ttf", "NotoSans-Regular.ttf", "DejaVuSans.ttf" },
    { "LiberationSans-Bold.ttf", "Arimo-Bold.ttf", "NotoSans-Bold.ttf", "DejaVuSans-Bold.ttf" },
    { "LiberationSans-Italic.ttf", "Arimo-Italic.ttf", "NotoSans-Italic.ttf", "DejaVuSans-Oblique.ttf" },
    { "LiberationSans-BoldItalic.ttf", "Arimo-BoldItalic.ttf", "NotoSans-BoldItalic.ttf", "DejaVuSans-BoldOblique.ttf" },
    { "LiberationSerif-Regular.ttf", "Tinos-Regular.ttf", "NotoSerif-Regular.ttf", "DejaVuSerif.ttf" },
    { "LiberationSerif-Bold.ttf", "Tinos-Bold.ttf", "NotoSerif-Bold.ttf", "DejaVuSerif-Bold.ttf" },
    { "LiberationSerif-Italic.ttf", "Tinos-Italic.ttf", "NotoSerif-Italic.ttf", "DejaVuSerif-Italic.ttf" },
    { "LiberationSerif-BoldItalic.ttf", "Tinos-BoldItalic.ttf", "NotoSerif-BoldItalic.ttf", "DejaVuSerif-BoldItalic.ttf" },
};
static int find_in(const char* dir, const char* name, char* out, size_t cap, int depth){
    DIR* d = opendir(dir);
    if(!d) return 0;
    struct dirent* e;
    int ok = 0;
    while(!ok && (e = readdir(d))){
        if(e->d_name[0] == '.') continue;
        char p[1024]; snprintf(p, sizeof p, "%s/%s", dir, e->d_name);
        if(!strcmp(e->d_name, name)){ snprintf(out, cap, "%s", p); ok = 1; break; }
        struct stat st;
        if(depth > 0 && stat(p, &st) == 0 && S_ISDIR(st.st_mode)) ok = find_in(p, name, out, cap, depth - 1);
    }
    closedir(d);
    return ok;
}
static int font_path(const char* name, char* out, size_t cap){
    char home[900];
    const char* h = getenv("HOME");
    snprintf(home, sizeof home, "%s/.local/share/fonts", h ? h : "/nonexistent");
    const char* roots[] = { "/usr/share/fonts", "/usr/local/share/fonts", home };
    for(int i = 0; i < 3; i++) if(find_in(roots[i], name, out, cap, 4)) return 1;
    return 0;
}
#endif

static unsigned char* read_all(const char* path){
    FILE* f = fopen(path, "rb");
    if(!f) return NULL;
    fseek(f, 0, SEEK_END);
    long n = ftell(f);
    fseek(f, 0, SEEK_SET);
    unsigned char* b = n > 0 ? (unsigned char*)malloc((size_t)n) : NULL;
    if(b && fread(b, 1, (size_t)n, f) != (size_t)n){ free(b); b = NULL; }
    fclose(f);
    return b;
}

const unsigned char* host_font(int slot){
    static const unsigned char* cache[19];
    static int tried[19];
    if(slot < 0 || slot >= 19) return NULL;
    if(!tried[slot]){
        tried[slot] = 1;
        for(int i = 0; i < 4 && CAND[slot][i] && !cache[slot]; i++){
            char p[1024];
            if(font_path(CAND[slot][i], p, sizeof p)) cache[slot] = read_all(p);
        }
        if(!cache[slot] && slot != 0) cache[slot] = host_font(0);
        if(!cache[slot]){
            host_message("Vela", "Nenhuma fonte encontrada no sistema (procure por Segoe UI/Arial no Windows ou fonts-dejavu/fonts-noto no Linux).");
            exit(1);
        }
    }
    return cache[slot];
}
