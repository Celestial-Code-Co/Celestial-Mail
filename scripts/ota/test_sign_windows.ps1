<#
.SYNOPSIS
  Automated validation and regression tests for scripts/ota/sign_windows.ps1.
  Compatible with Windows PowerShell 5.1 and PowerShell 7+.
  Uses only ephemeral self-signed test certificates created in memory and cleans
  up temporary keys/store entries in finally blocks. Never touches production certs.
#>
[CmdletBinding()]
param()

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$scriptPath = Join-Path $PSScriptRoot 'sign_windows.ps1'
$shellExe = (Get-Process -Id $PID).Path
$passed = 0
$failed = 0

function Invoke-SignScript {
  param(
    [string[]]$ScriptArgs,
    [hashtable]$EnvOverrides = @{}
  )

  $saved = @{}
  $keys = @(
    'WINDOWS_SIGNING_CERT_PFX_BASE64',
    'WINDOWS_SIGNING_CERT_PASSWORD',
    'WINDOWS_SIGNING_TIMESTAMP_URL'
  )
  foreach ($k in $keys) {
    $saved[$k] = [System.Environment]::GetEnvironmentVariable($k, 'Process')
    [System.Environment]::SetEnvironmentVariable($k, $null, 'Process')
  }
  foreach ($kv in $EnvOverrides.GetEnumerator()) {
    [System.Environment]::SetEnvironmentVariable($kv.Key, $kv.Value, 'Process')
  }
  try {
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    $output = (& $shellExe -NoProfile -NonInteractive -File $scriptPath @ScriptArgs 2>&1 | Out-String)
    $rc = $LASTEXITCODE
    $ErrorActionPreference = $prevEap
    return [PSCustomObject]@{ ExitCode = $rc; Output = $output }
  } finally {
    foreach ($k in $keys) {
      [System.Environment]::SetEnvironmentVariable($k, $saved[$k], 'Process')
    }
  }
}

function Assert-Test {
  param(
    [string]$Name,
    [scriptblock]$Body
  )
  try {
    & $Body
    Write-Host "PASS: $Name"
    $script:passed++
  } catch {
    Write-Host "FAIL: $Name -> $($_.Exception.Message)" -ForegroundColor Red
    $script:failed++
  }
}

function New-EphemeralSelfSignedCert {
  param(
    [Parameter(Mandatory = $true)][string]$Subject,
    [Parameter(Mandatory = $true)][string]$EkuOid,
    [Parameter(Mandatory = $true)][DateTimeOffset]$NotBefore,
    [Parameter(Mandatory = $true)][DateTimeOffset]$NotAfter,
    [System.Security.Cryptography.X509Certificates.X509KeyUsageFlags]$KeyUsage = [System.Security.Cryptography.X509Certificates.X509KeyUsageFlags]::DigitalSignature
  )

  $rsa = [System.Security.Cryptography.RSA]::Create(2048)
  try {
    $req = New-Object System.Security.Cryptography.X509Certificates.CertificateRequest(
      $Subject,
      $rsa,
      [System.Security.Cryptography.HashAlgorithmName]::SHA256,
      [System.Security.Cryptography.RSASignaturePadding]::Pkcs1
    )
    $kuExt = New-Object System.Security.Cryptography.X509Certificates.X509KeyUsageExtension($KeyUsage, $true)
    $req.CertificateExtensions.Add($kuExt)

    $oids = New-Object System.Security.Cryptography.OidCollection
    [void]$oids.Add((New-Object System.Security.Cryptography.Oid($EkuOid)))
    $ekuExt = New-Object System.Security.Cryptography.X509Certificates.X509EnhancedKeyUsageExtension($oids, $false)
    $req.CertificateExtensions.Add($ekuExt)

    return $req.CreateSelfSigned($NotBefore, $NotAfter)
  } finally {
    $rsa.Dispose()
  }
}

# 1. PowerShell AST syntax validation
Assert-Test 'sign_windows.ps1 parses with zero syntax errors' {
  $tokens = $null
  $parseErrors = $null
  [void][System.Management.Automation.Language.Parser]::ParseFile($scriptPath, [ref]$tokens, [ref]$parseErrors)
  if ($parseErrors.Count -gt 0) {
    throw ($parseErrors | ForEach-Object { $_.Message }) -join '; '
  }
}

# 2. Static check: sign_windows.ps1 never passes /p to signtool
Assert-Test 'sign_windows.ps1 does not pass /p password arg to signtool' {
  $content = Get-Content -LiteralPath $scriptPath -Raw
  if ($content -match "'/p'" -or $content -match '"/p"') {
    throw 'Found /p password argument in sign_windows.ps1!'
  }
}

# 3. Missing credentials behavior
Assert-Test 'missing cert fails closed with -RequireSigning' {
  $r = Invoke-SignScript -ScriptArgs @('-Mode', 'check-config', '-RequireSigning')
  if ($r.ExitCode -eq 0) { throw 'Expected non-zero exit code when cert is missing and -RequireSigning is set.' }
}

Assert-Test 'missing cert warns and exits 0 without -RequireSigning' {
  $r = Invoke-SignScript -ScriptArgs @('-Mode', 'check-config')
  if ($r.ExitCode -ne 0) { throw "Expected exit code 0 without -RequireSigning, got $($r.ExitCode): $($r.Output)" }
}

# 4. Missing password and invalid base64 / corrupt PFX
Assert-Test 'base64 without password fails closed' {
  $r = Invoke-SignScript -ScriptArgs @('-Mode', 'check-config', '-RequireSigning') -EnvOverrides @{
    WINDOWS_SIGNING_CERT_PFX_BASE64 = 'AQID'
  }
  if ($r.ExitCode -eq 0 -or $r.Output -notmatch 'WINDOWS_SIGNING_CERT_PASSWORD') {
    throw "Expected missing-password failure, got rc=$($r.ExitCode): $($r.Output)"
  }
}

Assert-Test 'invalid base64 fails cleanly without echoing secret' {
  $secretPwd = 'TestOnlyDummyPass_998877!'
  $r = Invoke-SignScript -ScriptArgs @('-Mode', 'check-config', '-RequireSigning') -EnvOverrides @{
    WINDOWS_SIGNING_CERT_PFX_BASE64 = '!!!not-base64!!!'
    WINDOWS_SIGNING_CERT_PASSWORD   = $secretPwd
  }
  if ($r.ExitCode -eq 0) { throw 'Expected failure for invalid base64.' }
  if ($r.Output.Contains($secretPwd)) { throw 'Password leaked into output!' }
}

Assert-Test 'corrupt PFX bytes fail import cleanly without echoing secret' {
  $secretPwd = 'TestOnlyDummyPass_Corrupt!'
  $b64 = [Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes('not-a-valid-pfx-container'))
  $r = Invoke-SignScript -ScriptArgs @('-Mode', 'check-config', '-RequireSigning') -EnvOverrides @{
    WINDOWS_SIGNING_CERT_PFX_BASE64 = $b64
    WINDOWS_SIGNING_CERT_PASSWORD   = $secretPwd
  }
  if ($r.ExitCode -eq 0) { throw 'Expected failure for corrupt PFX.' }
  if ($r.Output.Contains($secretPwd)) { throw 'Password leaked into output!' }
}

# 5. Invalid timestamp URLs
foreach ($badUrl in @('ftp://timestamp.example.com', 'http://user:pass@timestamp.example.com', 'http://bad host/ts', 'https://ts.example.com/#frag')) {
  Assert-Test "invalid timestamp URL rejected: $badUrl" {
    $r = Invoke-SignScript -ScriptArgs @('-Mode', 'check-config', '-RequireSigning', '-TimestampUrl', $badUrl)
    if ($r.ExitCode -eq 0 -or $r.Output -notmatch 'timestamp URL') {
      throw "Expected timestamp URL rejection for '$badUrl', got rc=$($r.ExitCode): $($r.Output)"
    }
  }
}

# 6. Ephemeral in-memory certificate validation tests (no CertEnroll, no production keys)
$tmpDir = Join-Path ([System.IO.Path]::GetTempPath()) "celestial-sign-test-$([Guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Path $tmpDir -Force | Out-Null
try {
  $testPwd = 'EphemeralTestPwd!42'
  $nowUtc = [DateTimeOffset]::UtcNow

  # 6a. Valid self-signed Code Signing cert (untrusted root!)
  $csCert = New-EphemeralSelfSignedCert `
    -Subject 'CN=Celestial Test Code Signing' `
    -EkuOid '1.3.6.1.5.5.7.3.3' `
    -NotBefore $nowUtc.AddDays(-1) `
    -NotAfter $nowUtc.AddDays(7)
  try {
    $csPfxB64 = [Convert]::ToBase64String($csCert.Export([System.Security.Cryptography.X509Certificates.X509ContentType]::Pfx, $testPwd))
    $csThumb = $csCert.Thumbprint
    $csPubPath = Join-Path $tmpDir 'pub-only.cer'
    [System.IO.File]::WriteAllBytes($csPubPath, $csCert.Export([System.Security.Cryptography.X509Certificates.X509ContentType]::Cert))
  } finally {
    $csCert.Dispose()
  }

  Assert-Test 'wrong PFX password fails without leaking password' {
    $wrong = 'WrongPasswordShouldNeverPrint_123!'
    $r = Invoke-SignScript -ScriptArgs @('-Mode', 'check-config', '-RequireSigning') -EnvOverrides @{
      WINDOWS_SIGNING_CERT_PFX_BASE64 = $csPfxB64
      WINDOWS_SIGNING_CERT_PASSWORD   = $wrong
    }
    if ($r.ExitCode -eq 0) { throw 'Expected wrong password failure.' }
    if ($r.Output.Contains($wrong) -or $r.Output.Contains($csPfxB64)) {
      throw 'Sensitive credential material leaked into output!'
    }
  }

  Assert-Test 'certificate without private key is rejected' {
    $r = Invoke-SignScript -ScriptArgs @('-Mode', 'check-config', '-RequireSigning', '-PfxPath', $csPubPath)
    if ($r.ExitCode -eq 0 -or $r.Output -notmatch 'private key') {
      throw "Expected missing private key rejection, got rc=$($r.ExitCode): $($r.Output)"
    }
  }

  Assert-Test 'self-signed Code Signing cert reports metadata and untrusted chain, and fails -RequireSigning' {
    $r = Invoke-SignScript -ScriptArgs @('-Mode', 'check-config', '-RequireSigning') -EnvOverrides @{
      WINDOWS_SIGNING_CERT_PFX_BASE64 = $csPfxB64
      WINDOWS_SIGNING_CERT_PASSWORD   = $testPwd
    }
    if ($r.ExitCode -eq 0) { throw 'Untrusted self-signed cert must fail -RequireSigning!' }
    if ($r.Output -notmatch 'Subject:\s+CN=Celestial Test Code Signing') { throw "Missing Subject in output: $($r.Output)" }
    if ($r.Output -notmatch 'Issuer:\s+CN=Celestial Test Code Signing') { throw "Missing Issuer in output: $($r.Output)" }
    if ($r.Output -notmatch 'CodeSigningEKU:\s+True') { throw "Missing CodeSigningEKU in output: $($r.Output)" }
    if ($r.Output -notmatch 'ChainTrusted:\s+False') { throw "Must report ChainTrusted: False, got: $($r.Output)" }
    if ($r.Output -notmatch 'NOT trusted') { throw "Must warn that chain is NOT trusted: $($r.Output)" }
    if ($r.Output.Contains($testPwd) -or $r.Output.Contains($csPfxB64)) { throw 'Secret material leaked!' }

    $storeCheck = New-Object System.Security.Cryptography.X509Certificates.X509Store('My', 'CurrentUser')
    $storeCheck.Open('ReadOnly')
    try {
      $leftover = $storeCheck.Certificates.Find('FindByThumbprint', $csThumb, $false)
      if ($leftover.Count -ne 0) { throw 'check-config must not leave certificate in CurrentUser\My!' }
    } finally { $storeCheck.Close(); $storeCheck.Dispose() }
  }

  Assert-Test 'sign-file removes temporary cert from CurrentUser\My even when signing fails' {
    $dummy = Join-Path $tmpDir 'dummy.bin'
    [System.IO.File]::WriteAllBytes($dummy, [byte[]](0x4D, 0x5A, 0x90, 0x00))
    $r = Invoke-SignScript -ScriptArgs @('-Mode', 'sign-file', '-FilePath', $dummy, '-TimestampUrl', 'http://127.0.0.1:1/ts', '-RequireSigning') -EnvOverrides @{
      WINDOWS_SIGNING_CERT_PFX_BASE64 = $csPfxB64
      WINDOWS_SIGNING_CERT_PASSWORD   = $testPwd
    }
    if ($r.ExitCode -eq 0) { throw 'Expected sign-file to fail on dummy file / unreachable timestamp URL.' }
    if ($r.Output.Contains($testPwd) -or $r.Output.Contains($csPfxB64)) { throw 'Secret material leaked!' }

    $storeCheck = New-Object System.Security.Cryptography.X509Certificates.X509Store('My', 'CurrentUser')
    $storeCheck.Open('ReadOnly')
    try {
      $leftover = $storeCheck.Certificates.Find('FindByThumbprint', $csThumb, $false)
      if ($leftover.Count -ne 0) { throw 'Temporary signing certificate was left behind in CurrentUser\My!' }
    } finally { $storeCheck.Close(); $storeCheck.Dispose() }
  }

  # 6b. Expired Code Signing cert rejected
  $expCert = New-EphemeralSelfSignedCert `
    -Subject 'CN=Celestial Expired Test' `
    -EkuOid '1.3.6.1.5.5.7.3.3' `
    -NotBefore $nowUtc.AddDays(-10) `
    -NotAfter $nowUtc.AddDays(-1)
  try {
    $expB64 = [Convert]::ToBase64String($expCert.Export([System.Security.Cryptography.X509Certificates.X509ContentType]::Pfx, $testPwd))
  } finally {
    $expCert.Dispose()
  }

  Assert-Test 'expired certificate is rejected' {
    $r = Invoke-SignScript -ScriptArgs @('-Mode', 'check-config', '-RequireSigning') -EnvOverrides @{
      WINDOWS_SIGNING_CERT_PFX_BASE64 = $expB64
      WINDOWS_SIGNING_CERT_PASSWORD   = $testPwd
    }
    if ($r.ExitCode -eq 0 -or $r.Output -notmatch 'expired') {
      throw "Expected expired certificate rejection, got rc=$($r.ExitCode): $($r.Output)"
    }
  }

  # 6c. Wrong EKU cert (TLS Server Auth instead of Code Signing) rejected
  $sslCert = New-EphemeralSelfSignedCert `
    -Subject 'CN=Celestial SSL Test' `
    -EkuOid '1.3.6.1.5.5.7.3.1' `
    -NotBefore $nowUtc.AddDays(-1) `
    -NotAfter $nowUtc.AddDays(7)
  try {
    $sslB64 = [Convert]::ToBase64String($sslCert.Export([System.Security.Cryptography.X509Certificates.X509ContentType]::Pfx, $testPwd))
  } finally {
    $sslCert.Dispose()
  }

  Assert-Test 'certificate without Code Signing EKU is rejected' {
    $r = Invoke-SignScript -ScriptArgs @('-Mode', 'check-config', '-RequireSigning') -EnvOverrides @{
      WINDOWS_SIGNING_CERT_PFX_BASE64 = $sslB64
      WINDOWS_SIGNING_CERT_PASSWORD   = $testPwd
    }
    if ($r.ExitCode -eq 0 -or $r.Output -notmatch 'Code Signing EKU') {
      throw "Expected missing Code Signing EKU rejection, got rc=$($r.ExitCode): $($r.Output)"
    }
  }

  # 7. Regression tests for persisted private-key container cleanup & PS 5.1 stderr handling
  $cngKeysDir = Join-Path $env:APPDATA 'Microsoft\Crypto\Keys'
  function Get-CngKeySnapshot {
    if (-not (Test-Path -LiteralPath $cngKeysDir)) { return @() }
    return @(Get-ChildItem -LiteralPath $cngKeysDir -File -Force -ErrorAction SilentlyContinue | ForEach-Object { $_.Name })
  }

  Assert-Test 'sign-file rejects invalid/expired cert without creating persisted key containers' {
    $before = Get-CngKeySnapshot
    $dummy = Join-Path $tmpDir 'dummy-exp.bin'
    [System.IO.File]::WriteAllBytes($dummy, [byte[]](0x4D, 0x5A, 0x90, 0x00))
    $r = Invoke-SignScript -ScriptArgs @('-Mode', 'sign-file', '-FilePath', $dummy, '-TimestampUrl', 'http://127.0.0.1:1/ts', '-RequireSigning') -EnvOverrides @{
      WINDOWS_SIGNING_CERT_PFX_BASE64 = $expB64
      WINDOWS_SIGNING_CERT_PASSWORD   = $testPwd
    }
    if ($r.ExitCode -eq 0) { throw 'Expected sign-file to fail on expired cert.' }
    $after = Get-CngKeySnapshot
    $leaked = @($after | Where-Object { $before -notcontains $_ })
    if ($leaked.Count -gt 0) {
      throw "Persisted CNG key container leaked after PFX inspection failure: $($leaked -join ', ')"
    }
  }

  Assert-Test 'sign-file cleans up persisted CNG key container when signing fails after import' {
    $before = Get-CngKeySnapshot
    $dummy = Join-Path $tmpDir 'dummy-fail-clean.bin'
    [System.IO.File]::WriteAllBytes($dummy, [byte[]](0x4D, 0x5A, 0x90, 0x00))
    $r = Invoke-SignScript -ScriptArgs @('-Mode', 'sign-file', '-FilePath', $dummy, '-TimestampUrl', 'http://127.0.0.1:1/ts', '-RequireSigning') -EnvOverrides @{
      WINDOWS_SIGNING_CERT_PFX_BASE64 = $csPfxB64
      WINDOWS_SIGNING_CERT_PASSWORD   = $testPwd
    }
    if ($r.ExitCode -eq 0) { throw 'Expected sign-file to fail.' }
    $after = Get-CngKeySnapshot
    $leaked = @($after | Where-Object { $before -notcontains $_ })
    if ($leaked.Count -gt 0) {
      throw "Persisted CNG key container leaked after signing failure: $($leaked -join ', ')"
    }
  }

  Assert-Test 'existing certificate thumbprint with private key is preserved and no extra key container is leaked' {
    $preCertBytes = [Convert]::FromBase64String($csPfxB64)
    $preCert = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2(
      $preCertBytes,
      $testPwd,
      ([System.Security.Cryptography.X509Certificates.X509KeyStorageFlags]::UserKeySet -bor [System.Security.Cryptography.X509Certificates.X509KeyStorageFlags]::PersistKeySet)
    )
    $preStore = New-Object System.Security.Cryptography.X509Certificates.X509Store('My', 'CurrentUser')
    $preStore.Open('ReadWrite')
    $preStore.Add($preCert)
    try {
      $before = Get-CngKeySnapshot
      $dummy = Join-Path $tmpDir 'dummy-existing.bin'
      [System.IO.File]::WriteAllBytes($dummy, [byte[]](0x4D, 0x5A, 0x90, 0x00))
      $r = Invoke-SignScript -ScriptArgs @('-Mode', 'sign-file', '-FilePath', $dummy, '-TimestampUrl', 'http://127.0.0.1:1/ts', '-RequireSigning') -EnvOverrides @{
        WINDOWS_SIGNING_CERT_PFX_BASE64 = $csPfxB64
        WINDOWS_SIGNING_CERT_PASSWORD   = $testPwd
      }
      if ($r.ExitCode -eq 0) { throw 'Expected sign-file to fail on dummy file / unreachable timestamp.' }
      if ($r.Output -notmatch 'already present') { throw "Expected existing-thumbprint preservation message, got: $($r.Output)" }

      $found = $preStore.Certificates.Find('FindByThumbprint', $csThumb, $false)
      if ($found.Count -ne 1 -or -not $found[0].HasPrivateKey) {
        throw 'Pre-existing certificate or its private key was modified or removed!'
      }
      $after = Get-CngKeySnapshot
      $leaked = @($after | Where-Object { $before -notcontains $_ })
      if ($leaked.Count -gt 0) {
        throw "Extra CNG key container leaked for pre-existing thumbprint: $($leaked -join ', ')"
      }
    } finally {
      try { $preStore.Remove($preCert) } catch {}
      try { $preStore.Close(); $preStore.Dispose() } catch {}
      try {
        $rsa = [System.Security.Cryptography.X509Certificates.RSACertificateExtensions]::GetRSAPrivateKey($preCert)
        if ($rsa -is [System.Security.Cryptography.RSACng]) { $rsa.Key.Delete() }
        if ($null -ne $rsa) { $rsa.Dispose() }
      } catch {}
      $preCert.Reset(); $preCert.Dispose()
    }
  }

  Assert-Test 'existing public-only certificate thumbprint fails closed without deleting existing entry' {
    $pubCert = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2($csPubPath)
    $preStore = New-Object System.Security.Cryptography.X509Certificates.X509Store('My', 'CurrentUser')
    $preStore.Open('ReadWrite')
    $preStore.Add($pubCert)
    try {
      $before = Get-CngKeySnapshot
      $dummy = Join-Path $tmpDir 'dummy-existing-pub.bin'
      [System.IO.File]::WriteAllBytes($dummy, [byte[]](0x4D, 0x5A, 0x90, 0x00))
      $r = Invoke-SignScript -ScriptArgs @('-Mode', 'sign-file', '-FilePath', $dummy, '-TimestampUrl', 'http://127.0.0.1:1/ts', '-RequireSigning') -EnvOverrides @{
        WINDOWS_SIGNING_CERT_PFX_BASE64 = $csPfxB64
        WINDOWS_SIGNING_CERT_PASSWORD   = $testPwd
      }
      if ($r.ExitCode -eq 0 -or $r.Output -notmatch 'without a usable private key') {
        throw "Expected fail-closed rejection for public-only existing cert, got rc=$($r.ExitCode): $($r.Output)"
      }
      $found = $preStore.Certificates.Find('FindByThumbprint', $csThumb, $false)
      if ($found.Count -ne 1) { throw 'Pre-existing public-only certificate was removed!' }
      $after = Get-CngKeySnapshot
      $leaked = @($after | Where-Object { $before -notcontains $_ })
      if ($leaked.Count -gt 0) {
        throw "CNG key container leaked on public-only existing thumbprint: $($leaked -join ', ')"
      }
    } finally {
      try { $preStore.Remove($pubCert) } catch {}
      try { $preStore.Close(); $preStore.Dispose() } catch {}
      $pubCert.Reset(); $pubCert.Dispose()
    }
  }

  # Helpers parsed from sign_windows.ps1 AST for targeted store fault & native stderr unit tests.
  $astTokens = $null
  $astErrors = $null
  $ast = [System.Management.Automation.Language.Parser]::ParseFile($scriptPath, [ref]$astTokens, [ref]$astErrors)
  $invokeNativeDef = $ast.Find({ param($n) $n -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Invoke-NativeCommand' }, $true).Extent.Text

  Assert-Test 'store open failure prevents persisted key import and leaks no container' {
    $before = Get-CngKeySnapshot
    $dummy = Join-Path $tmpDir 'dummy-store-open-fail.bin'
    [System.IO.File]::WriteAllBytes($dummy, [byte[]](0x4D, 0x5A, 0x90, 0x00))
    $src = Get-Content -LiteralPath $scriptPath -Raw
    $patched = $src -replace '(?sm)function Open-TargetCertStore \{.*?^\}', "function Open-TargetCertStore { throw 'simulated store open failure' }"
    $patchedPath = Join-Path $tmpDir 'sign_open_fail.ps1'
    [System.IO.File]::WriteAllText($patchedPath, $patched, (New-Object System.Text.UTF8Encoding($false)))

    $savedB64 = [System.Environment]::GetEnvironmentVariable('WINDOWS_SIGNING_CERT_PFX_BASE64', 'Process')
    $savedPwd = [System.Environment]::GetEnvironmentVariable('WINDOWS_SIGNING_CERT_PASSWORD', 'Process')
    [System.Environment]::SetEnvironmentVariable('WINDOWS_SIGNING_CERT_PFX_BASE64', $csPfxB64, 'Process')
    [System.Environment]::SetEnvironmentVariable('WINDOWS_SIGNING_CERT_PASSWORD', $testPwd, 'Process')
    try {
      $prevEap = $ErrorActionPreference
      $ErrorActionPreference = 'Continue'
      $out = (& $shellExe -NoProfile -NonInteractive -File $patchedPath -Mode sign-file -FilePath $dummy -RequireSigning 2>&1 | Out-String)
      $rc = $LASTEXITCODE
      $ErrorActionPreference = $prevEap
    } finally {
      [System.Environment]::SetEnvironmentVariable('WINDOWS_SIGNING_CERT_PFX_BASE64', $savedB64, 'Process')
      [System.Environment]::SetEnvironmentVariable('WINDOWS_SIGNING_CERT_PASSWORD', $savedPwd, 'Process')
    }
    if ($rc -eq 0 -or $out -notmatch 'simulated store open failure') {
      throw "Expected store open failure, got rc=$($rc): $out"
    }
    $after = Get-CngKeySnapshot
    $leaked = @($after | Where-Object { $before -notcontains $_ })
    if ($leaked.Count -gt 0) {
      throw "CNG key container leaked on store open failure: $($leaked -join ', ')"
    }
  }

  Assert-Test 'store add failure cleans up persisted private-key container immediately' {
    $before = Get-CngKeySnapshot
    $dummy = Join-Path $tmpDir 'dummy-store-add-fail.bin'
    [System.IO.File]::WriteAllBytes($dummy, [byte[]](0x4D, 0x5A, 0x90, 0x00))
    $src = Get-Content -LiteralPath $scriptPath -Raw
    $patched = $src -replace '\$store\.Add\(\$cert\)', "throw 'simulated store add failure'"
    $patchedPath = Join-Path $tmpDir 'sign_add_fail.ps1'
    [System.IO.File]::WriteAllText($patchedPath, $patched, (New-Object System.Text.UTF8Encoding($false)))

    $savedB64 = [System.Environment]::GetEnvironmentVariable('WINDOWS_SIGNING_CERT_PFX_BASE64', 'Process')
    $savedPwd = [System.Environment]::GetEnvironmentVariable('WINDOWS_SIGNING_CERT_PASSWORD', 'Process')
    [System.Environment]::SetEnvironmentVariable('WINDOWS_SIGNING_CERT_PFX_BASE64', $csPfxB64, 'Process')
    [System.Environment]::SetEnvironmentVariable('WINDOWS_SIGNING_CERT_PASSWORD', $testPwd, 'Process')
    try {
      $prevEap = $ErrorActionPreference
      $ErrorActionPreference = 'Continue'
      $out = (& $shellExe -NoProfile -NonInteractive -File $patchedPath -Mode sign-file -FilePath $dummy -RequireSigning 2>&1 | Out-String)
      $rc = $LASTEXITCODE
      $ErrorActionPreference = $prevEap
    } finally {
      [System.Environment]::SetEnvironmentVariable('WINDOWS_SIGNING_CERT_PFX_BASE64', $savedB64, 'Process')
      [System.Environment]::SetEnvironmentVariable('WINDOWS_SIGNING_CERT_PASSWORD', $savedPwd, 'Process')
    }
    if ($rc -eq 0 -or $out -notmatch 'simulated store add failure') {
      throw "Expected store add failure, got rc=$($rc): $out"
    }
    $after = Get-CngKeySnapshot
    $leaked = @($after | Where-Object { $before -notcontains $_ })
    if ($leaked.Count -gt 0) {
      throw "CNG key container leaked on store add failure: $($leaked -join ', ')"
    }
  }

  Assert-Test 'Invoke-NativeCommand captures stderr with exit code 0 without terminating under Stop' {
    $sb = [scriptblock]::Create($invokeNativeDef)
    . $sb
    $ErrorActionPreference = 'Stop'
    $res = Invoke-NativeCommand -FilePath 'cmd.exe' -Arguments @('/c', 'echo out-ok & echo warn-err 1>&2 & exit /b 0')
    if ($ErrorActionPreference -ne 'Stop') {
      throw "ErrorActionPreference was not restored to Stop (got $ErrorActionPreference)"
    }
    if ($res.ExitCode -ne 0) { throw "Expected exit code 0, got $($res.ExitCode)" }
    if ($res.Output -notmatch 'out-ok' -or $res.Output -notmatch 'warn-err') {
      throw "Missing stdout/stderr output: $($res.Output)"
    }
  }

  Assert-Test 'Invoke-NativeCommand captures stderr with nonzero exit code without NativeCommandError' {
    $sb = [scriptblock]::Create($invokeNativeDef)
    . $sb
    $ErrorActionPreference = 'Stop'
    $res = Invoke-NativeCommand -FilePath 'cmd.exe' -Arguments @('/c', 'echo out-fail & echo err-detail 1>&2 & exit /b 7')
    if ($ErrorActionPreference -ne 'Stop') {
      throw "ErrorActionPreference was not restored to Stop (got $ErrorActionPreference)"
    }
    if ($res.ExitCode -ne 7) { throw "Expected exit code 7, got $($res.ExitCode)" }
    if ($res.Output -notmatch 'out-fail' -or $res.Output -notmatch 'err-detail') {
      throw "Missing stdout/stderr output: $($res.Output)"
    }
  }
} finally {
  if (Test-Path -LiteralPath $tmpDir) {
    Remove-Item -LiteralPath $tmpDir -Recurse -Force -ErrorAction SilentlyContinue
  }
}

Write-Host ""
Write-Host "sign_windows.ps1 test summary: passed=$passed failed=$failed"
if ($failed -ne 0) {
  exit 1
}
