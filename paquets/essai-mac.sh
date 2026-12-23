#!/bin/bash
# Copie l'application depuis l'image disque, puis ouvre un projet. À lancer sur
# une machine de test.
set -euo pipefail
cd "$(dirname "$0")/.."
version=$1
puce=$2
volume=target/volume
hdiutil attach "target/paquets/TerrainForMaker-$version-Mac-$puce.dmg" -mountpoint "$volume" -nobrowse
cp -R "$volume/Terrain for Maker.app" /Applications/
hdiutil detach "$volume"
app="/Applications/Terrain for Maker.app"
codesign --verify --strict "$app"

# Comme un double clic sur l'application.
capture="$PWD/target/capture.png"
open -n "$app" --env TERRAIN_CAPTURE="$capture" --args "$PWD/tests/exemple.terrain"
for _ in $(seq 60); do
    sleep 1
    if [ -s "$capture" ] && ! pgrep -x terrain-for-maker >/dev/null; then
        rm -rf "$app"
        echo "Copie et ouverture réussies."
        exit 0
    fi
done
echo "L'application n'a pas ouvert le projet ou ne s'est pas fermée."
exit 1
