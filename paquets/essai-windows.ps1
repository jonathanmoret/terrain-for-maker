# Installe le paquet Windows, ouvre un projet par son type de fichier, puis
# désinstalle. À lancer sur une machine de test.
param([Parameter(Mandatory)][string]$Version)
$ErrorActionPreference = "Stop"
Set-Location "$PSScriptRoot/.."
$installer = Resolve-Path "target/paquets/TerrainForMaker-$Version-Windows-installateur.exe"
$folder = "$env:LOCALAPPDATA\Programs\Terrain for Maker"

$setup = Start-Process $installer -ArgumentList "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART" -Wait -PassThru
if ($setup.ExitCode -ne 0) { throw "L'installation a échoué : code $($setup.ExitCode)." }
if (-not (Test-Path "$folder\terrain-for-maker.exe")) { throw "Le programme n'est pas installé dans $folder." }

# Comme un double clic sur le projet.
$env:TERRAIN_CAPTURE = Join-Path (Get-Location) "target\capture.png"
Start-Process (Resolve-Path tests/exemple.terrain)
$limit = (Get-Date).AddSeconds(120)
do {
    Start-Sleep 1
    $running = Get-Process terrain-for-maker -ErrorAction SilentlyContinue
} while (($running -or -not (Test-Path $env:TERRAIN_CAPTURE)) -and (Get-Date) -lt $limit)
if ($running) { throw "L'application ne s'est pas fermée." }
if (-not (Test-Path $env:TERRAIN_CAPTURE)) { throw "L'application n'a pas ouvert le projet." }

Start-Process "$folder\unins000.exe" -ArgumentList "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART" -Wait
for ($i = 0; $i -lt 30 -and (Test-Path "$folder\terrain-for-maker.exe"); $i++) { Start-Sleep 1 }
if (Test-Path "$folder\terrain-for-maker.exe") { throw "La désinstallation a laissé le programme." }
if (Test-Path "HKCU:\Software\Classes\TerrainForMaker.projet") { throw "La désinstallation a laissé le type de fichier." }
Write-Output "Installation, ouverture et désinstallation réussies."
