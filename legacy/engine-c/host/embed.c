/* embed.c — gera um .c com um arquivo embutido (terminado em NUL).
 *   embed <entrada> <saida.c> <simbolo>
 * Ferramenta de build (roda no PC que compila); substitui o xxd. */
#include <stdio.h>
#include <stdlib.h>

int main(int argc, char** argv){
    if(argc != 4){ fprintf(stderr, "uso: embed <entrada> <saida.c> <simbolo>\n"); return 2; }
    FILE* in = fopen(argv[1], "rb");
    if(!in){ perror(argv[1]); return 1; }
    FILE* out = fopen(argv[2], "w");
    if(!out){ perror(argv[2]); return 1; }
    fprintf(out, "/* gerado por host/embed.c a partir de %s */\nconst unsigned char %s[] = {\n", argv[1], argv[3]);
    unsigned long n = 0;
    int c;
    while((c = fgetc(in)) != EOF){
        fprintf(out, "%u,", (unsigned)c);
        if(++n % 24 == 0) fputc('\n', out);
    }
    fprintf(out, "0\n};\nconst unsigned int %s_len = %lu;\n", argv[3], n);
    fclose(in);
    fclose(out);
    return 0;
}
