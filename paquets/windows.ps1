# Prépare les fichiers Windows à partir du programme déjà compilé : un
# installateur, et le programme seul pour l'utiliser sans l'installer.
param([Parameter(Mandatory)][string]$Version)
$ErrorActionPreference = "Stop"
Set-Location "$PSScriptRoot/.."
New-Item -ItemType Directory -Force target/paquets | Out-Null

& "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" /Qp "/DVersion=$Version" paquets\windows.iss
if ($LASTEXITCODE -ne 0) { throw "Inno Setup a échoué." }
Copy-Item target/release/terrain-for-maker.exe "target/paquets/TerrainForMaker-$Version-Windows-portable.exe"
