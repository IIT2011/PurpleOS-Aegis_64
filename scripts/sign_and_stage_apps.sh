#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

resolve_key() {
    local name="$1"
    for dir in "${AEGIS_KEY_DIR:-}" "$HOME/.purpleos-keys" "$ROOT/.purpleos-keys" "$ROOT/keys"; do
        if [[ -n "$dir" && -f "$dir/$name" ]]; then
            echo "$dir/$name"
            return 0
        fi
    done
    return 1
}

CREATOR_KEY="${CREATOR_KEY:-$(resolve_key creator_private_key.pem || echo "$ROOT/.purpleos-keys/creator_private_key.pem")}"
CREATOR_PASS_FILE="$(dirname -- "$CREATOR_KEY")/creator_key.txt"
if [[ ! -f "$CREATOR_KEY" ]]; then
    echo "Creator key not found at $CREATOR_KEY" >&2
    exit 1
fi

# Unlock and validate the Creator key before staging files or changing any
# generated signing outputs. This catches bad env, file, and interactive input.
if [[ -f "$CREATOR_PASS_FILE" ]]; then
    if ! openssl pkey -in "$CREATOR_KEY" -passin "file:$CREATOR_PASS_FILE" -noout >/dev/null 2>&1; then
        echo "Wrong passphrase!" >&2
        exit 1
    fi
elif [[ -z "${AEGIS_CREATOR_KEY_PASSPHRASE:-}" ]]; then
    IFS= read -r -s -p "Enter Creator key passphrase: " AEGIS_CREATOR_KEY_PASSPHRASE
    printf '\n'
    export AEGIS_CREATOR_KEY_PASSPHRASE
    if ! openssl pkey -in "$CREATOR_KEY" -passin env:AEGIS_CREATOR_KEY_PASSPHRASE -noout >/dev/null 2>&1; then
        echo "Wrong passphrase!" >&2
        unset AEGIS_CREATOR_KEY_PASSPHRASE
        exit 1
    fi
else
    if ! openssl pkey -in "$CREATOR_KEY" -passin env:AEGIS_CREATOR_KEY_PASSPHRASE -noout >/dev/null 2>&1; then
        echo "Wrong passphrase!" >&2
        exit 1
    fi
fi

TERM_KEY="$(resolve_key terminal_publisher.pem)"
FILES_KEY="$(resolve_key purple_files_publisher.pem)"
SETTINGS_KEY="$(resolve_key purple_settings_publisher.pem)"
MONITOR_KEY="$(resolve_key purple_monitor_publisher.pem)"

TERM_PUB="$(openssl pkey -in "$TERM_KEY" -pubout -outform DER | tail -c 32 | python3 -c 'import sys; print(sys.stdin.buffer.read().hex())')"
FILES_PUB="$(openssl pkey -in "$FILES_KEY" -pubout -outform DER | tail -c 32 | python3 -c 'import sys; print(sys.stdin.buffer.read().hex())')"
SETTINGS_PUB="$(openssl pkey -in "$SETTINGS_KEY" -pubout -outform DER | tail -c 32 | python3 -c 'import sys; print(sys.stdin.buffer.read().hex())')"
MONITOR_PUB="$(openssl pkey -in "$MONITOR_KEY" -pubout -outform DER | tail -c 32 | python3 -c 'import sys; print(sys.stdin.buffer.read().hex())')"
VLC_PUB="$(awk '$1 == "vlc" { print $2 }' build/applications/trust.policy)"
if VLC_KEY="$(resolve_key vlc_publisher.pem 2>/dev/null)"; then
    VLC_PUB="$(openssl pkey -in "$VLC_KEY" -pubout -outform DER | tail -c 32 | python3 -c 'import sys; print(sys.stdin.buffer.read().hex())')"
fi

# Application sources live in the dedicated applications repository
# (sibling checkout by default; override with PURPLE_APPS_DIR).
PURPLE_APPS_DIR="${PURPLE_APPS_DIR:-../Aegis_Purple-Applications/applications}"
cp "$PURPLE_APPS_DIR/purple-terminal/build/terminal.apapplication" "build/applications/terminal.apapplication"
cp "$PURPLE_APPS_DIR/purple-files/build/purple.files.apapplication" "build/applications/purple.files.apapplication"
cp "$PURPLE_APPS_DIR/purple-settings/build/purple.settings.apapplication" "build/applications/purple.settings.apapplication"
if [[ -f "$PURPLE_APPS_DIR/purple-monitor/build/purple.monitor.apapplication" ]]; then
    cp "$PURPLE_APPS_DIR/purple-monitor/build/purple.monitor.apapplication" "build/applications/purple.monitor.apapplication"
fi
mkdir -p build/user_applications
if [[ -f "$PURPLE_APPS_DIR/vlc/build/vlc.apapplication" ]]; then
    # VLC is not core: preinstall it into each account's user apps folder.
    cp "$PURPLE_APPS_DIR/vlc/build/vlc.apapplication" "build/user_applications/vlc.apapplication"
fi

cat > build/applications/trust.policy <<EOF
APTRUST1
terminal $TERM_PUB 6 2
purple.files $FILES_PUB 6 2
vlc ${VLC_PUB:-b0de26cb9d3d192db8356e14a57217a3cd84bb0ed9fce882411a48aa0ee7de3f} 2 2
purple.settings $SETTINGS_PUB 6 2
purple.monitor $MONITOR_PUB 2 2
EOF

echo "Generating and signing build/cmd.dtbase..."
AEGIS_CREATOR_PRIVATE_KEY="$CREATOR_KEY" python3 scripts/generate_cmd_dtbase.py build/cmd.dtbase

echo "Signing build/applications/trust.policy with Creator RSA-2048 key..."
python3 scripts/package_gui_app.py sign-policy build/applications/trust.policy --key "$CREATOR_KEY"

echo "Building target/Aegisx64.efi and signing the disk kernel..."
KERNEL=target/x86_64-unknown-none/debug/aegis64
python3 scripts/build_aegis_efi.py --development --build-kernel --signing-key "$CREATOR_KEY" "$@"

echo "Rebuilding build/disk.img with the signed /System/Kernel files..."
python3 build/mkpfs2_disk build/disk.img --applications-dir build/applications \
    --user-applications-dir build/user_applications \
    --kernel "$KERNEL" --kernel-signature target/kernel.sig

echo "Rebuilding build/aegis64-uefi.img..."
python3 scripts/build_uefi_disk.py --development --system-disk build/disk.img build/aegis64-uefi.img build/esp.img

echo "[OK] Terminal (scrolling), Purple Files, and Purple Settings are signed and packaged!"
