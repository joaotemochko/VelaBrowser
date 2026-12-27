#!/usr/bin/env bash
# Baixa as dependencias em C do Vela (scripts/deps.txt), confere o SHA-256
# de cada uma, extrai e aplica as correcoes de scripts/patches/.
# Por padrao so o QuickJS (third_party/quickjs); --legacy traz tambem as do
# motor C antigo. So baixa o que falta.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DL="$ROOT/third_party/dl"
mkdir -p "$DL"
FORCE=0; LEGACY=0
for a in "$@"; do
    case "$a" in
        --force) FORCE=1 ;;
        --legacy) LEGACY=1 ;;
    esac
done

while read -r name plat kind sha dest url; do
    case "$name" in ''|\#*) continue ;; esac
    case "$plat" in
        all|linux) ;;
        legacy) [ "$LEGACY" = 1 ] || continue ;;
        *) continue ;;
    esac
    target="$ROOT/$dest"
    [ -e "$target" ] && [ "$FORCE" = 0 ] && continue
    if [ "$kind" = file ]; then file="$target"; else file="$DL/$name.$kind"; fi
    mkdir -p "$(dirname "$file")"
    echo "  baixando $name"
    curl -fsSL --proto '=https' -o "$file" "$url"
    got="$(sha256sum "$file" | cut -d' ' -f1)"
    if [ "$got" != "$sha" ]; then
        rm -f "$file"
        echo "SHA-256 de $name nao confere (esperado $sha, veio $got)." >&2
        exit 1
    fi
    if [ "$kind" != file ]; then
        mkdir -p "$target"
        if [ "$kind" = txz ]; then tar -xJf "$file" --strip-components=1 -C "$target"; else tar -xzf "$file" --strip-components=1 -C "$target"; fi
    fi
done < "$ROOT/scripts/deps.txt"

# correcoes locais (scripts/patches/*.txt): exatas e idempotentes.
# A primeira linha de cada patch e o arquivo, a partir da raiz.
for pf in "$ROOT"/scripts/patches/*.txt; do
    [ -e "$pf" ] || continue
    rel="$(head -1 "$pf" | tr -d '\r')"
    targets=("$ROOT/$rel")
    if [ "$LEGACY" = 1 ] && [ "${rel#third_party/}" != "$rel" ]; then targets+=("$ROOT/legacy/engine-c/$rel"); fi
    for target in "${targets[@]}"; do
        [ -e "$target" ] || continue
        perl -e '
            local $/; open P, "<", $ARGV[0] or die; my $p = <P>; close P; $p =~ s/\r\n/\n/g;
            my ($old) = $p =~ /^--- antes\n(.*?)^--- depois\n/ms;
            my ($new) = $p =~ /^--- depois\n(.*?)^--- fim/ms;
            open T, "<", $ARGV[1] or die "sem $ARGV[1]\n"; my $t = <T>; close T;
            exit 0 if index($t, $new) >= 0;
            my $i = index($t, $old);
            die "o patch $ARGV[0] nao casa com $ARGV[1] (a dependencia mudou?)\n" if $i < 0;
            substr($t, $i, length $old) = $new;
            open T, ">", $ARGV[1] or die; print T $t; close T;
            print "  patch aplicado: $ARGV[0] -> $ARGV[1]\n";' "$pf" "$target"
    done
done
echo "  dependencias prontas"
