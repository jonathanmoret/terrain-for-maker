# Installe chaque paquet Windows, ouvre un projet par son type de fichier, puis
# désinstalle. À lancer en administrateur, sur une machine de test.
param([Parameter(Mandatory)][string]$Version)
$ErrorActionPreference = "Stop"
Set-Location "$PSScriptRoot/.."
$packages = Resolve-Path target/paquets

function Invoke-Setup([string]$Program, [string[]]$Arguments) {
    $process = Start-Process $Program -ArgumentList $Arguments -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "$Program a échoué : code $($process.ExitCode)." }
}

# Comme un double clic sur le projet. Le programme lancé doit être celui du
# dossier d'installation.
function Test-Project([string]$Folder) {
    if (-not (Test-Path "$Folder\terrain-for-maker.exe")) { throw "Le programme n'est pas installé dans $Folder." }
    $env:TERRAIN_CAPTURE = Join-Path (Get-Location) "target\capture.png"
    Remove-Item $env:TERRAIN_CAPTURE -ErrorAction SilentlyContinue
    Start-Process (Resolve-Path tests/exemple.terrain)
    $limit = (Get-Date).AddSeconds(90)
    $path = $null
    do {
        Start-Sleep -Milliseconds 200
        $running = Get-Process terrain-for-maker -ErrorAction SilentlyContinue
        if ($running.Path) { $path = $running.Path }
    } while (($running -or -not (Test-Path $env:TERRAIN_CAPTURE)) -and (Get-Date) -lt $limit)
    if ($running) { throw "L'application ne s'est pas fermée." }
    if (-not (Test-Path $env:TERRAIN_CAPTURE)) { throw "L'application n'a pas ouvert le projet." }
    if ($path -ne "$Folder\terrain-for-maker.exe") { throw "Un autre programme a ouvert le projet : $path." }
}

function Test-Removed([string]$Folder, [string]$Classes) {
    for ($i = 0; $i -lt 30 -and (Test-Path "$Folder\terrain-for-maker.exe"); $i++) { Start-Sleep 1 }
    if (Test-Path "$Folder\terrain-for-maker.exe") { throw "La désinstallation a laissé le programme." }
    if (Test-Path "$Classes\TerrainForMaker.projet") { throw "La désinstallation a laissé le type de fichier." }
}

$quiet = "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"
$folder = "$env:LOCALAPPDATA\Programs\Terrain for Maker"
Invoke-Setup "$packages\TerrainForMaker-$Version-Windows-installateur.exe" $quiet
Test-Project $folder
Invoke-Setup "$folder\unins000.exe" $quiet
Test-Removed $folder "HKCU:\Software\Classes"
Write-Output "Installateur : installation, ouverture et désinstallation réussies."

$msi = "$packages\TerrainForMaker-$Version-Windows.msi"
$folder = "$env:ProgramFiles\Terrain for Maker"
Invoke-Setup "msiexec.exe" "/i", "`"$msi`"", "/qn", "/norestart"
if (-not (Test-Path "$env:ProgramData\Microsoft\Windows\Start Menu\Programs\Terrain for Maker.lnk")) {
    throw "Le menu Démarrer n'a pas de raccourci."
}
Test-Project $folder
Invoke-Setup "msiexec.exe" "/x", "`"$msi`"", "/qn", "/norestart"
Test-Removed $folder "HKLM:\Software\Classes"
Write-Output "MSI : installation, ouverture et désinstallation réussies."
