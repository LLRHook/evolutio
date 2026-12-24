; Inno Setup script for Evolutio (unsigned Windows installer).
; Version and paths are supplied by packaging/windows/build-windows.ps1 from Cargo.toml.

#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif
#ifndef MyAppArch
  #define MyAppArch "x86_64"
#endif

[Setup]
AppId={{8D6B5F61-2C63-4B21-A5B1-E0A3D86B0101}
AppName=Evolutio
AppVersion={#MyAppVersion}
AppPublisher=Evolutio Contributors
DefaultDirName={autopf}\Evolutio
DefaultGroupName=Evolutio
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir={#MyOutputDir}
OutputBaseFilename=Evolutio-{#MyAppVersion}-windows-{#MyAppArch}-setup
SetupIconFile={#MySourceDir}\evolutio.ico
UninstallDisplayIcon={app}\evolutio.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#MySourceDir}\evolutio.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#MySourceDir}\evolutio.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#MySourceDir}\FamiljenGrotesk-OFL.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#MySourceDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#MySourceDir}\THIRD-PARTY-LICENSES"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Evolutio"; Filename: "{app}\evolutio.exe"; IconFilename: "{app}\evolutio.ico"
Name: "{autoprograms}\Evolutio Recovery"; Filename: "{app}\evolutio.exe"; Parameters: "--recover"; IconFilename: "{app}\evolutio.ico"
Name: "{autodesktop}\Evolutio"; Filename: "{app}\evolutio.exe"; IconFilename: "{app}\evolutio.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\evolutio.exe"; Description: "{cm:LaunchProgram,Evolutio}"; Flags: nowait postinstall skipifsilent
