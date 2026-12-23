; Installateur Windows (Inno Setup 6) :
;   iscc /DVersion=1.0.0 paquets\windows.iss
; Il s'installe pour l'utilisateur actuel, sans droits d'administrateur.

#define Nom "Terrain for Maker"
#define Programme "terrain-for-maker.exe"
#define TypeFichier "TerrainForMaker.projet"

[Setup]
AppId={{B0A6C5B4-6D0B-4C55-9E0B-3D1D4B7E5A21}
AppName={#Nom}
AppVersion={#Version}
AppVerName={#Nom} {#Version}
DefaultDirName={autopf}\{#Nom}
DefaultGroupName={#Nom}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
ChangesAssociations=yes
UninstallDisplayIcon={app}\{#Programme}
SetupIconFile=icone.ico
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
OutputDir=..\target\paquets
OutputBaseFilename=TerrainForMaker-{#Version}-Windows-installateur

[Languages]
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"

[Tasks]
Name: "bureau"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\{#Programme}"; DestDir: "{app}"; Flags: ignoreversion
Source: "LICENCES.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#Nom}"; Filename: "{app}\{#Programme}"
Name: "{autodesktop}\{#Nom}"; Filename: "{app}\{#Programme}"; Tasks: bureau

[Registry]
; Un double clic sur un projet ouvre l'application.
Root: HKA; Subkey: "Software\Classes\.terrain"; ValueType: string; ValueData: "{#TypeFichier}"; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\.terrain\OpenWithProgids"; ValueType: string; ValueName: "{#TypeFichier}"; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\{#TypeFichier}"; ValueType: string; ValueData: "Projet de terrain"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\{#TypeFichier}\DefaultIcon"; ValueType: string; ValueData: "{app}\{#Programme},0"
Root: HKA; Subkey: "Software\Classes\{#TypeFichier}\shell\open\command"; ValueType: string; ValueData: """{app}\{#Programme}"" ""%1"""

[Run]
Filename: "{app}\{#Programme}"; Description: "{cm:LaunchProgram,{#Nom}}"; Flags: nowait postinstall skipifsilent
