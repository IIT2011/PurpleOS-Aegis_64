#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

CREATOR_KEY="${CREATOR_KEY:-keys/creator_private_key.pem}"
if [[ ! -f "$CREATOR_KEY" ]]; then
    echo "Creator key not found at $CREATOR_KEY" >&2
    exit 1
fi

TERM_PUB="$(openssl pkey -in keys/terminal_publisher.pem -pubout -outform DER | tail -c 32 | xxd -p -c 64)"
FILES_PUB="$(openssl pkey -in keys/purple_files_publisher.pem -pubout -outform DER | tail -c 32 | xxd -p -c 64)"
SETTINGS_PUB="$(openssl pkey -in keys/purple_settings_publisher.pem -pubout -outform DER | tail -c 32 | xxd -p -c 64)"
VLC_PUB="$(awk '$1 == "vlc" { print $2 }' build/applications/trust.policy)"

cp "Apps Sources/Terminal/build/terminal.apapplication" "build/applications/terminal.apapplication"
cp "Apps Sources/Purple Files/build/purple.files.apapplication" "build/applications/purple.files.apapplication"
cp "Apps Sources/purple-settings/build/purple.settings.apapplication" "build/applications/purple.settings.apapplication"

cat > build/applications/trust.policy <<EOF
APTRUST1
terminal $TERM_PUB 6 2
purple.files $FILES_PUB 6 2
vlc ${VLC_PUB:-b0de26cb9d3d192db8356e14a57217a3cd84bb0ed9fce882411a48aa0ee7de3f} 2 2
purple.settings $SETTINGS_PUB 6 2
EOF

if [[ -z "${AEGIS_CREATOR_KEY_PASSPHRASE:-}" && ! -f "keys/creator_key.txt" ]]; then
    IFS= read -r -s -p "Enter Creator key passphrase: " AEGIS_CREATOR_KEY_PASSPHRASE
    echo ""
    export AEGIS_CREATOR_KEY_PASSPHRASE
    if ! openssl pkey -in "$CREATOR_KEY" -passin env:AEGIS_CREATOR_KEY_PASSPHRASE -noout >/dev/null 2>&1; then
        echo "[ERROR] Wrong passphrase for $CREATOR_KEY (or unable to decode key)." >&2
        exit 1
    fi
fi

echo "Generating and signing build/cmd.dtbase..."
python3 scripts/generate_cmd_dtbase.py build/cmd.dtbase

echo "Signing build/applications/trust.policy with Creator RSA-2048 key..."
python3 scripts/package_gui_app.py sign-policy build/applications/trust.policy --key "$CREATOR_KEY"

echo "Rebuilding build/disk.img..."
python3 build/mkpfs2_disk build/disk.img --applications build/applications

echo "Rebuilding signed target/Aegisx64.efi & build/aegis64-uefi.img..."
python3 scripts/build_aegis_efi.py --development --signing-key "$CREATOR_KEY"
python3 scripts/build_uefi_disk.py --development --system-disk build/disk.img build/aegis64-uefi.img build/esp.img

echo "[OK] Terminal (scrolling), Purple Files, and Purple Settings are signed and packaged!"
