; Celestial Mail - Inno Setup Installer Script
; Company: Celestial Code Co
; Target: Windows 10 and Windows 11 (x64)

#define MyAppName "Celestial Mail"
#define MyAppVersion "1.0.0"
#define MyAppFullVersion "1.0.0.1"
#define MyAppPublisher "Celestial Code Co"
#define MyAppExeName "celestial_mail.exe"
#define MyReleaseDir "C:\Projects\Celestial Mail\celestial_mail\build\windows\x64\runner\Release"
#define MyIconPath "C:\Projects\Celestial Mail\celestial_mail\assets\images\CelestialMail.ico"
#define MyOutputDir "C:\Projects\Celestial Mail\releases\windows"

[Setup]
; Stable Application Identifier for upgrades and existing installation detection
AppId={{B8E4C7A2-5D3F-4E91-9A6B-2C1D8F4E7A3B}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppCopyright=Copyright (C) 2026 {#MyAppPublisher}. All rights reserved.

; Installation directory and permissions
DefaultDirName={autopf}\{#MyAppPublisher}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableDirPage=no
DisableProgramGroupPage=auto
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog

; Architecture and OS requirements (Windows 10 / 11 x64)
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0

; Upgrade & existing installation handling
UsePreviousAppDir=yes
UsePreviousGroup=yes
UsePreviousTasks=yes
CloseApplications=yes
CloseApplicationsFilter=celestial_mail.exe
RestartApplications=yes

; Output configuration
OutputDir={#MyOutputDir}
OutputBaseFilename=CelestialMail-Setup
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern

; Branding (official Celestial Mail icon)
SetupIconFile={#MyIconPath}
UninstallDisplayIcon={app}\{#MyAppExeName}
UninstallDisplayName={#MyAppName}

; Installer executable version metadata
VersionInfoVersion={#MyAppFullVersion}
VersionInfoCompany={#MyAppPublisher}
VersionInfoDescription={#MyAppName} Installer
VersionInfoProductName={#MyAppName}
VersionInfoProductVersion={#MyAppFullVersion}
VersionInfoCopyright=Copyright (C) 2026 {#MyAppPublisher}. All rights reserved.

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
; Include the complete Windows Release directory (executable, all DLLs, and data\)
Source: "{#MyReleaseDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
; Start Menu shortcuts
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\{#MyAppExeName}"
Name: "{group}\{cm:UninstallProgram,{#MyAppName}}"; Filename: "{uninstallexe}"; IconFilename: "{app}\{#MyAppExeName}"
; Optional Desktop shortcut
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
; Launch application after installation
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#MyAppName}}"; Flags: nowait postinstall skipifsilent
