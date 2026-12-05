$ErrorActionPreference = "Stop"

$ReleaseDir = "C:\Projects\Celestial Mail\celestial_mail\build\windows\x64\runner\Release"
$AssetsDir = "C:\Projects\Celestial Mail\celestial_mail\assets\images"
$PackagingDir = "C:\Projects\Celestial Mail\packaging\windows"
$OutputDir = "C:\Projects\Celestial Mail\releases\windows"
$StagingDir = Join-Path $PackagingDir "msix_staging"

$IsccExe = "C:\Program Files\Inno Setup 7\ISCC.exe"
$MakeAppxExe = "C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\makeappx.exe"

# 1. Pre-flight verification
$RequiredFiles = @(
    "celestial_mail.exe",
    "celestial_mail_engine.dll",
    "cnativeapi.dll",
    "desktop_drop_plugin.dll",
    "flutter_windows.dll",
    "local_notifier_plugin.dll",
    "pasteboard_plugin.dll",
    "sqlite3.dll",
    "sqlite3_flutter_libs_plugin.dll",
    "url_launcher_windows_plugin.dll",
    "data\app.so",
    "data\icudtl.dat"
)

if (-not (Test-Path $ReleaseDir)) {
    throw "Windows Release directory not found: $ReleaseDir"
}

foreach ($rel in $RequiredFiles) {
    $full = Join-Path $ReleaseDir $rel
    if (-not (Test-Path $full)) {
        throw "Missing required release file: $full"
    }
}

$IconPath = Join-Path $AssetsDir "CelestialMail.ico"
if (-not (Test-Path $IconPath)) {
    throw "Official icon not found: $IconPath"
}

New-Item -ItemType Directory -Path $OutputDir -Force | Out-Null

# 2. Build Inno Setup EXE Installer
if (-not (Test-Path $IsccExe)) {
    throw "Inno Setup compiler not found: $IsccExe"
}
Write-Host "Building CelestialMail-Setup.exe..."
& $IsccExe (Join-Path $PackagingDir "CelestialMail.iss")
if ($LASTEXITCODE -ne 0) {
    throw "ISCC.exe failed with exit code $LASTEXITCODE"
}

# 3. Stage and build MSIX package
if (-not (Test-Path $MakeAppxExe)) {
    throw "makeappx.exe not found: $MakeAppxExe"
}
Write-Host "Staging MSIX payload..."
if (Test-Path $StagingDir) {
    Remove-Item $StagingDir -Recurse -Force
}
New-Item -ItemType Directory -Path (Join-Path $StagingDir "Assets") -Force | Out-Null

Copy-Item (Join-Path $ReleaseDir "*") -Destination $StagingDir -Recurse -Force
Copy-Item (Join-Path $PackagingDir "AppxManifest.xml") -Destination (Join-Path $StagingDir "AppxManifest.xml") -Force
Copy-Item (Join-Path $AssetsDir "CelestialMail_StoreLogo_50x50.png") -Destination (Join-Path $StagingDir "Assets\StoreLogo.png") -Force
Copy-Item (Join-Path $AssetsDir "CelestialMail_Logo_44x44.png") -Destination (Join-Path $StagingDir "Assets\Square44x44Logo.png") -Force
Copy-Item (Join-Path $AssetsDir "CelestialMail_Logo_150x150.png") -Destination (Join-Path $StagingDir "Assets\Square150x150Logo.png") -Force

$MsixOut = Join-Path $OutputDir "CelestialMail.msix"
Write-Host "Building CelestialMail.msix..."
& $MakeAppxExe pack /d $StagingDir /p $MsixOut /o
if ($LASTEXITCODE -ne 0) {
    throw "makeappx.exe failed with exit code $LASTEXITCODE"
}

Write-Host "Done. Artifacts in ${OutputDir}:"
Get-ChildItem $OutputDir | Select-Object Name, Length
