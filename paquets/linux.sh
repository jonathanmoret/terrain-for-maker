#!/bin/bash
# Prépare les paquets Linux à partir du programme déjà compilé : un paquet
# Debian et Ubuntu, et une archive pour les autres distributions.
set -euo pipefail
cd "$(dirname "$0")/.."
version=$1
sortie=target/paquets
racine=target/paquet-linux
rm -rf "$racine"
mkdir -p "$sortie" "$racine/DEBIAN" "$racine/usr/bin" "$racine/usr/share/"{applications,mime/packages,icons/hicolor/256x256/apps,doc/terrain-for-maker}

install -m 755 target/release/terrain-for-maker "$racine/usr/bin/"
install -m 644 paquets/terrain-for-maker.desktop "$racine/usr/share/applications/"
install -m 644 paquets/terrain-for-maker.xml "$racine/usr/share/mime/packages/"
install -m 644 paquets/icone.png "$racine/usr/share/icons/hicolor/256x256/apps/terrain-for-maker.png"
install -m 644 paquets/LICENCES.txt "$racine/usr/share/doc/terrain-for-maker/"
cat > "$racine/DEBIAN/control" <<FIN
Package: terrain-for-maker
Version: $version
Section: graphics
Priority: optional
Architecture: amd64
Installed-Size: $(du -sk "$racine/usr" | cut -f1)
Depends: libc6 (>= 2.35), libgcc-s1, libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libvulkan1
Recommends: mesa-vulkan-drivers, xdg-desktop-portal
Maintainer: Terrain for Maker <terrain-for-maker@localhost>
Description: Éditeur de terrain pour les makers
 Modelage de terrains de 10 à 50 cm, puis export pour l'impression 3D, la
 découpe laser, le tracé ou en heightmap.
FIN
dpkg-deb --root-owner-group --build "$racine" "$sortie/TerrainForMaker-$version-Linux.deb"

dossier=TerrainForMaker-$version
rm -rf "target/$dossier"
mkdir "target/$dossier"
cp target/release/terrain-for-maker paquets/{LICENCES.txt,icone.png} "target/$dossier/"
tar -czf "$sortie/TerrainForMaker-$version-Linux.tar.gz" -C target "$dossier"
