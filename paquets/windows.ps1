# Prépare les fichiers Windows à partir du programme déjà compilé : un
# installateur pour une personne, un paquet MSI pour déployer l'application sur
# plusieurs ordinateurs, et le programme seul pour l'utiliser sans l'installer.
param([Parameter(Mandatory)][string]$Version)
$ErrorActionPreference = "Stop"
Set-Location "$PSScriptRoot/.."
New-Item -ItemType Directory -Force target/paquets | Out-Null

& "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" /Qp "/DVersion=$Version" paquets\windows.iss
if ($LASTEXITCODE -ne 0) { throw "Inno Setup a échoué." }

$wix = "${env:ProgramFiles(x86)}\WiX Toolset v3.14\bin"
& "$wix\candle.exe" -nologo -arch x64 "-dVersion=$Version" -out target\windows.wixobj paquets\windows.wxs
if ($LASTEXITCODE -ne 0) { throw "WiX n'a pas compilé le paquet." }
& "$wix\light.exe" -nologo -spdb -out "target\paquets\TerrainForMaker-$Version-Windows.msi" target\windows.wixobj
if ($LASTEXITCODE -ne 0) { throw "WiX n'a pas assemblé le paquet." }

Copy-Item target/release/terrain-for-maker.exe "target/paquets/TerrainForMaker-$Version-Windows-portable.exe"
