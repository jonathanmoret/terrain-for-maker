#!/bin/bash
# Installe le paquet Debian, ouvre un projet, puis désinstalle. À lancer sur
# une machine de test.
set -euo pipefail
cd "$(dirname "$0")/.."
version=$1
sudo apt-get install -y xvfb libglib2.0-bin desktop-file-utils shared-mime-info
desktop-file-validate paquets/terrain-for-maker.desktop
sudo apt-get install -y "./target/paquets/TerrainForMaker-$version-Linux.deb"

# Comme le font les gestionnaires de fichiers. xdg-mime ne lit que le contenu
# quand aucun bureau n'est lancé, et répond alors « zip ».
type=$(gio info -a standard::content-type tests/exemple.terrain | sed -n 's/.*content-type: //p')
[ "$type" = application/x-terrain-for-maker ] || { echo "Type de fichier inattendu : $type"; exit 1; }
grep -q "application/x-terrain-for-maker=terrain-for-maker.desktop" /usr/share/applications/mimeinfo.cache

TERRAIN_CAPTURE=target/capture.png timeout 120 xvfb-run -a -s "-screen 0 1280x800x24" \
    /usr/bin/terrain-for-maker tests/exemple.terrain
test -s target/capture.png

sudo apt-get remove -y terrain-for-maker
[ ! -e /usr/bin/terrain-for-maker ]
tar -tzf "target/paquets/TerrainForMaker-$version-Linux.tar.gz"
echo "Installation, ouverture et désinstallation réussies."
