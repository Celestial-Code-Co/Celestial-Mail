; ============================================================
; CELESTIAL MAIL - WINDOWS INSTALLER
; Organization: Celestial Code Co
; Platform: Windows 10 / Windows 11 (64-bit)
; Installer: Inno Setup 7
; ============================================================

#define MyAppName "Celestial Mail"
#define MyAppVersion "2.0.0"
#define MyAppFullVersion "2.0.0.1"
#define MyAppPublisher "Celestial Code Co"
#define MyAppExeName "celestial_mail.exe"

#define MyRepoRoot "..\.."
#define MyReleaseDir MyRepoRoot + "\celestial_mail\build\windows\x64\runner\Release"
#define MyIconPath MyRepoRoot + "\celestial_mail\assets\images\CelestialMail.ico"
#define MyLicensePath MyRepoRoot + "\LICENSE"
#define MyInfoAfterPath MyRepoRoot + "\After Installation.txt"
#define MyOutputDir MyRepoRoot + "\releases\windows"

[Setup]
; Application identity - preserve this ID for upgrades
AppId={{B8E4C7A2-5D3F-4E91-9A6B-2C1D8F4E7A3B}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppCopyright=Copyright (C) 2026 {#MyAppPublisher}. All rights reserved.

; Installation directory
DefaultDirName={autopf}\{#MyAppPublisher}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableDirPage=no
DisableProgramGroupPage=auto

; Always use the configured installation directory.
; Do not reuse an old nested installation directory.
UsePreviousAppDir=no
UsePreviousGroup=yes
UsePreviousTasks=yes

; Permissions (app-local VC++ runtime DLLs work for both admin and per-user installs)
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog

; Windows architecture
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0

; Application handling
CloseApplications=yes
CloseApplicationsFilter=celestial_mail.exe
RestartApplications=no

; Installer output
OutputDir={#MyOutputDir}
OutputBaseFilename=CelestialMail-Setup-{#MyAppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

; Branding & documentation
SetupIconFile={#MyIconPath}
LicenseFile={#MyLicensePath}
InfoAfterFile={#MyInfoAfterPath}
UninstallDisplayIcon={app}\{#MyAppExeName}
UninstallDisplayName={#MyAppName}

; Version metadata
VersionInfoVersion={#MyAppFullVersion}
VersionInfoCompany={#MyAppPublisher}
VersionInfoDescription={#MyAppName} Windows Installer
VersionInfoProductName={#MyAppName}
VersionInfoProductVersion={#MyAppFullVersion}
VersionInfoCopyright=Copyright (C) 2026 {#MyAppPublisher}. All rights reserved.

; Installation logging
SetupLogging=yes

; Optional Authenticode signing of both installer and uninstaller.
; Enable in CI / signed builds via:
;   ISCC /S"celestial_signtool=..." /DSignUninstaller=1 packaging\windows\CelestialMail.iss
#ifdef SignUninstaller
SignTool=celestial_signtool
SignedUninstaller=yes
#endif

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional shortcuts:"; Flags: unchecked

[Files]
; Copy the complete Flutter Windows Release directory directly into {app}.
; Includes executable, Rust engine, plugin DLLs, SQLite, app-local VC++ runtime DLLs, and data\.
Source: "{#MyReleaseDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
; Start Menu shortcuts
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{group}\Uninstall {#MyAppName}"; Filename: "{uninstallexe}"

; Optional desktop shortcut
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
; Launch after installation
Filename: "{app}\{#MyAppExeName}"; Description: "Launch Celestial Mail"; Flags: postinstall nowait skipifsilent
