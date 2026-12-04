#!/usr/bin/env bash
set -euo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
server=${1:-target/debug/lune}
adapter=${2:-plugins/qbittorrent/target/debug/lune-qbittorrent}
chromium=()
if [[ -n ${3:-} ]]; then
    chromium=(--chromium "$3")
fi

for scenario in browser source-switch adult-browse pwa profile provider-proxy home-douban live-experience parental-control; do
    python3 "scripts/$scenario-smoke.py" "$server" "${chromium[@]}"
done
python3 web/src/downloads.browser.py "$server" --adapter "$adapter" "${chromium[@]}"
