/* embed.c — gera um .c com um arquivo embutido (terminado em NUL).
 *   embed <entrada> <saida.c> <simbolo> [inserir.js]
 * Com `inserir.js`, o conteudo dele entra antes do ultimo "})();" da entrada
 * (o prelude e um IIFE: a compatibilidade precisa do mesmo escopo).
 * Ferramenta de build (roda no PC que compila); substitui o xxd. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static char* slurp(const char* path, long* n){
    FILE* f = fopen(path, "rb");
    if(!f){ perror(path); exit(1); }
    fseek(f, 0, SEEK_END); *n = ftell(f); fseek(f, 0, SEEK_SET);
    char* b = (char*)malloc((size_t)*n + 1);
    if(fread(b, 1, (size_t)*n, f) != (size_t)*n){ perror(path); exit(1); }
    b[*n] = 0;
    fclose(f);
    return b;
}

int main(int argc, char** argv){
    if(argc != 4 && argc != 5){ fprintf(stderr, "uso: embed <entrada> <saida.c> <simbolo> [inserir.js]\n"); return 2; }
    long n = 0, m = 0;
    char* in = slurp(argv[1], &n);
    char* ins = argc == 5 ? slurp(argv[4], &m) : NULL;
    long cut = n;
    if(ins){
        char* last = NULL;
        for(char* p = strstr(in, "})();"); p; p = strstr(p + 1, "})();")) last = p;
        if(!last){ fprintf(stderr, "embed: \"})();\" nao encontrado em %s\n", argv[1]); return 1; }
        cut = (long)(last - in);
    }
    FILE* out = fopen(argv[2], "w");
    if(!out){ perror(argv[2]); return 1; }
    fprintf(out, "/* gerado por host/embed.c a partir de %s%s%s */\nconst unsigned char %s[] = {\n", argv[1], ins ? " + " : "", ins ? argv[4] : "", argv[3]);
    unsigned long total = 0;
    #define PUT(c) do { fprintf(out, "%u,", (unsigned)(unsigned char)(c)); if(++total % 24 == 0) fputc('\n', out); } while(0)
    for(long i = 0; i < cut; i++) PUT(in[i]);
    if(ins){ PUT('\n'); for(long i = 0; i < m; i++) PUT(ins[i]); PUT('\n'); for(long i = cut; i < n; i++) PUT(in[i]); }
    fprintf(out, "0\n};\nconst unsigned int %s_len = %lu;\n", argv[3], total);
    fclose(out);
    return 0;
}
