; Deadlock Multiviewer — Inno Setup 6 Installer Script
; Per-user installation (no UAC admin prompt), Start Menu + Desktop shortcut,
; silent in-place upgrade support (/SP- /SILENT /CLOSEAPPLICATIONS /RESTARTAPPLICATIONS).

#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif

#ifndef SourceDir
  #define SourceDir "..\dist\Deadlock Multiviewer"
#endif

#ifndef OutputDir
  #define OutputDir "..\dist\release"
#endif

#define AppName "Deadlock Multiviewer"
#define AppExeName "DeadlockMultiviewer.exe"
#define AppPublisher "Predi-i"
#define AppURL "https://github.com/Predi-i/deadlock-multiviewer"

[Setup]
AppId={{7B4D5F1A-9E3C-4B28-9A1D-6C0E4F82B193}}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppURL}
AppSupportURL={#AppURL}/issues
AppUpdatesURL={#AppURL}/releases
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename=Deadlock-Multiviewer-{#AppVersion}-Setup
Compression=lzma2/normal
SolidCompression=yes
WizardStyle=modern
CloseApplications=force
RestartApplications=yes
UninstallDisplayIcon={app}\{#AppExeName}
LicenseFile=..\LICENSE
#ifdef AppIcon
SetupIconFile={#AppIcon}
#endif

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(AppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent
