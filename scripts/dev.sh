#!/bin/sh
# Run Tejp for development and restart it whenever it is rebuilt.
#
#   scripts/dev.sh [song] [tejp options]      (no song: the song picker)
#
# Rebuild from anywhere (cargo build) and the running app saves, exits while the
# transport is stopped, and starts again here with the new build. Quit with q.
cd "$(dirname "$0")/.." || exit 1
while :; do
    cargo build -q --bin tejp || { echo "build failed; fix it and press Enter to retry"; read -r _; continue; }
    ./target/debug/tejp "$@" --dev-reload
    [ $? -eq 75 ] || break
done
