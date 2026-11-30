#!/usr/bin/env bash
# Baixa as dependencias do motor do Vela (scripts/deps.txt), confere o
# SHA-256 de cada uma e extrai em legacy/engine-c/third_party/.
# No Linux o SDL2 vem do sistema (libsdl2-dev). So baixa o que falta.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TP="$ROOT/legacy/engine-c/third_party"
DL="$TP/dl"
mkdir -p "$DL"
FORCE=0; [ "${1:-}" = "--force" ] && FORCE=1

while read -r name plat kind sha dest url; do
    case "$name" in ''|\#*) continue ;; esac
    [ "$plat" = all ] || [ "$plat" = linux ] || continue
    target="$TP/$dest"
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
echo "  dependencias prontas em $TP"
