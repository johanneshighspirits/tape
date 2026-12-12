#!/bin/sh
# Run Tape for development and restart it whenever it is rebuilt.
#
#   scripts/dev.sh [song folder] [tape options]
#
# Rebuild from anywhere (cargo build) and the running app saves, exits while the
# transport is stopped, and starts again here with the new build. Quit with q.
cd "$(dirname "$0")/.." || exit 1
song="${1:-songs/first-takes}"
[ $# -gt 0 ] && shift
while :; do
    cargo build -q --bin tape || { echo "build failed; fix it and press Enter to retry"; read -r _; continue; }
    ./target/debug/tape "$song" --dev-reload "$@"
    [ $? -eq 75 ] || break
done
