#!/bin/bash
# Prépare l'application Mac et son image disque à partir du programme déjà
# compilé.
set -euo pipefail
cd "$(dirname "$0")/.."
version=$1
puce=$2
sortie=target/paquets
racine=target/paquet-mac
app="$racine/Terrain for Maker.app"
rm -rf "$racine"
mkdir -p "$sortie" "$app/Contents/"{MacOS,Resources}

cp target/release/terrain-for-maker "$app/Contents/MacOS/"
cp paquets/icone.icns paquets/LICENCES.txt "$app/Contents/Resources/"
cat > "$app/Contents/Info.plist" <<FIN
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Terrain for Maker</string>
  <key>CFBundleDisplayName</key><string>Terrain for Maker</string>
  <key>CFBundleIdentifier</key><string>fr.terrain-for-maker.editeur</string>
  <key>CFBundleExecutable</key><string>terrain-for-maker</string>
  <key>CFBundleIconFile</key><string>icone</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleDevelopmentRegion</key><string>fr</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
FIN
plutil -lint "$app/Contents/Info.plist"
# Signature locale, sans compte Apple : les Mac ARM refusent un programme qui
# n'en a aucune. macOS demande quand même une confirmation à la première
# ouverture.
codesign --force --sign - "$app"
codesign --verify --strict "$app"
ln -s /Applications "$racine/Applications"
hdiutil create -volname "Terrain for Maker" -srcfolder "$racine" -format UDZO -ov \
    "$sortie/TerrainForMaker-$version-Mac-$puce.dmg"
