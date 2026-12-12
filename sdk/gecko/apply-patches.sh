#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
gecko="${1:-$root/gecko-src/firefox}"

for p in "$root"/sdk/gecko/patches/*.patch; do
    if patch -p1 -R --dry-run -s -f -d "$gecko" <"$p" >/dev/null 2>&1; then
        echo "already applied: $(basename "$p")"
        continue
    fi
    echo "applying: $(basename "$p")"
    patch -p1 -N -f -d "$gecko" <"$p"
done

# Overlay the aegis64 widget backend sources (new files, not a patch).
overlay="$root/sdk/gecko/widget-aegis64"
if [ -d "$overlay" ]; then
    mkdir -p "$gecko/widget/aegis64"
    cp -f "$overlay"/* "$gecko/widget/aegis64/"
    echo "overlaid widget backend: widget/aegis64"
fi
