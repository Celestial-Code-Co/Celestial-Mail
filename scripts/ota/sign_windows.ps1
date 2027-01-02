<#
.SYNOPSIS
  Hardened Authenticode code-signing and verification helper for Celestial Mail Windows builds.

.DESCRIPTION
  Validates PFX signing certificates, signs Windows PE binaries (`celestial_mail_engine.dll`,
  `celestial_mail.exe`) and Inno Setup installers using `signtool.exe` with SHA-256 digest and
  RFC 3161 timestamping via a temporary `CurrentUser\My` certificate-store import (never passing
  the PFX password on the `signtool.exe` command line and never writing a temporary `.pfx` file
  when supplied via `WINDOWS_SIGNING_CERT_PFX_BASE64`), and cleans up imported certificates and
  private key containers in a guaranteed `finally` block.

  Compatible with both Windows PowerShell 5.1 and PowerShell 7+.

  No certificate contents or passwords are stored in this repository or printed to logs.
  Supply credentials via environment variables (GitHub Actions Secrets in CI):
    - WINDOWS_SIGNING_CERT_PFX_BASE64 : Base64-encoded PKCS#12 (.pfx) code-signing certificate
    - WINDOWS_SIGNING_CERT_PASSWORD   : Password protecting the PFX archive
    - WINDOWS_SIGNING_TIMESTAMP_URL   : Optional RFC 3161 timestamp server URL
                                        (default: http://timestamp.digicert.com)

  Alternatively, pass `-PfxPath` locally when testing with a local certificate file.

.EXAMPLE
  pwsh scripts/ota/sign_windows.ps1 -Mode check-config -RequireSigning
  pwsh scripts/ota/sign_windows.ps1 -Mode sign-release-dir -ReleaseDir celestial_mail\build\windows\x64\runner\Release -RequireSigning
  pwsh scripts/ota/sign_windows.ps1 -Mode sign-file -FilePath releases\windows\CelestialMail-Setup-2.0.0.exe -RequireSigning
  pwsh scripts/ota/sign_windows.ps1 -Mode verify-file -FilePath releases\windows\CelestialMail-Setup-2.0.0.exe
#>
[CmdletBinding()]
param(
  [Parameter(Mandatory = $true)]
  [ValidateSet('check-config', 'sign-file', 'verify-file', 'sign-release-dir')]
  [string]$Mode,

  [string]$FilePath,
  [string]$ReleaseDir,
  [string]$PfxPath,
  [string]$TimestampUrl = $(if ($env:WINDOWS_SIGNING_TIMESTAMP_URL) { $env:WINDOWS_SIGNING_TIMESTAMP_URL } else { 'http://timestamp.digicert.com' }),
  [switch]$RequireSigning
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$script:CodeSigningEkuOid = '1.3.6.1.5.5.7.3.3'

function Invoke-NativeCommand {
  param(
    [Parameter(Mandatory = $true)][string]$FilePath,
    [Parameter(Mandatory = $true)][string[]]$Arguments
  )

  # In Windows PowerShell 5.1, merging native stderr (2>&1) while
  # $ErrorActionPreference is 'Stop' turns any stderr line into a terminating
  # NativeCommandError before $LASTEXITCODE can be inspected.
  $prevEap = $ErrorActionPreference
  $global:LASTEXITCODE = 0
  try {
    $ErrorActionPreference = 'Continue'
    $rawOutput = @(& $FilePath @Arguments 2>&1)
    $rc = if ($null -eq $LASTEXITCODE) { 0 } else { [int]$LASTEXITCODE }
    $lines = New-Object 'System.Collections.Generic.List[string]'
    foreach ($item in $rawOutput) {
      if ($item -is [System.Management.Automation.ErrorRecord]) {
        if ($null -ne $item.Exception -and -not [string]::IsNullOrEmpty($item.Exception.Message)) {
          $lines.Add($item.Exception.Message)
        } else {
          $lines.Add([string]$item)
        }
      } elseif ($null -ne $item) {
        $lines.Add([string]$item)
      }
    }
    return [PSCustomObject]@{
      ExitCode = $rc
      Lines    = $lines.ToArray()
      Output   = ($lines.ToArray() -join [Environment]::NewLine)
    }
  } finally {
    $ErrorActionPreference = $prevEap
  }
}

function Open-TargetCertStore {
  $storeObj = New-Object System.Security.Cryptography.X509Certificates.X509Store(
    [System.Security.Cryptography.X509Certificates.StoreName]::My,
    [System.Security.Cryptography.X509Certificates.StoreLocation]::CurrentUser
  )
  $storeObj.Open([System.Security.Cryptography.X509Certificates.OpenFlags]::ReadWrite)
  return $storeObj
}

function Resolve-SignTool {
  $cmd = Get-Command signtool.exe -ErrorAction SilentlyContinue
  if ($cmd) { return $cmd.Source }

  $kitsRoot = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
  if (Test-Path -LiteralPath $kitsRoot) {
    $found = Get-ChildItem -LiteralPath $kitsRoot -Filter signtool.exe -Recurse -ErrorAction SilentlyContinue |
      Where-Object { $_.FullName -match '\\x64\\signtool\.exe$' } |
      Sort-Object FullName -Descending |
      Select-Object -First 1
    if ($found) { return $found.FullName }
  }
  throw 'signtool.exe not found. Install the Windows 10/11 SDK.'
}

function Assert-ValidTimestampUrl {
  param([Parameter(Mandatory = $true)][string]$Url)

  if ([string]::IsNullOrWhiteSpace($Url)) {
    throw 'WINDOWS_SIGNING_TIMESTAMP_URL is empty. Expected an http(s):// RFC 3161 endpoint.'
  }
  if ($Url -match '[\s\x00-\x1f\x7f]') {
    throw 'Invalid timestamp URL: contains whitespace or control characters.'
  }
  $parsed = $null
  if (-not [System.Uri]::TryCreate($Url, [System.UriKind]::Absolute, [ref]$parsed)) {
    throw "Invalid timestamp URL '$Url'. Expected an absolute http(s):// RFC 3161 endpoint."
  }
  if ($parsed.Scheme -notin @('http', 'https')) {
    throw "Invalid timestamp URL scheme '$($parsed.Scheme)'. Expected http or https."
  }
  if ([string]::IsNullOrWhiteSpace($parsed.Host)) {
    throw "Invalid timestamp URL '$Url': missing host."
  }
  if (-not [string]::IsNullOrEmpty($parsed.UserInfo)) {
    throw 'Invalid timestamp URL: embedded credentials are not allowed.'
  }
  if (-not [string]::IsNullOrEmpty($parsed.Fragment)) {
    throw 'Invalid timestamp URL: URL fragments are not allowed.'
  }
  return $parsed.AbsoluteUri
}

function ConvertTo-SecurePassword {
  param([AllowNull()][string]$Plain)

  $sec = New-Object System.Security.SecureString
  if (-not [string]::IsNullOrEmpty($Plain)) {
    foreach ($ch in $Plain.ToCharArray()) {
      $sec.AppendChar($ch)
    }
  }
  $sec.MakeReadOnly()
  return $sec
}

function Read-SigningPfxBytes {
  $result = [ordered]@{
    Bytes = $null
    Source = $null
    HasPassword = $false
  }

  if (-not [string]::IsNullOrWhiteSpace($PfxPath)) {
    if (-not (Test-Path -LiteralPath $PfxPath -PathType Leaf)) {
      throw "Specified -PfxPath does not exist: $PfxPath"
    }
    $full = [System.IO.Path]::GetFullPath($PfxPath)
    $bytes = [System.IO.File]::ReadAllBytes($full)
    if ($null -eq $bytes -or $bytes.Length -eq 0) {
      throw "Specified -PfxPath is empty: $full"
    }
    $result.Bytes = $bytes
    $result.Source = 'pfx-file'
    $result.HasPassword = -not [string]::IsNullOrEmpty($env:WINDOWS_SIGNING_CERT_PASSWORD)
    return $result
  }

  $b64 = $env:WINDOWS_SIGNING_CERT_PFX_BASE64
  if ([string]::IsNullOrWhiteSpace($b64)) {
    return $null
  }

  $pwd = $env:WINDOWS_SIGNING_CERT_PASSWORD
  if ([string]::IsNullOrWhiteSpace($pwd)) {
    throw 'WINDOWS_SIGNING_CERT_PFX_BASE64 is set but WINDOWS_SIGNING_CERT_PASSWORD is missing.'
  }

  try {
    $bytes = [Convert]::FromBase64String($b64.Trim())
  } catch {
    throw 'WINDOWS_SIGNING_CERT_PFX_BASE64 is not valid base64 certificate data.'
  }
  if ($null -eq $bytes -or $bytes.Length -eq 0) {
    throw 'WINDOWS_SIGNING_CERT_PFX_BASE64 decoded to empty certificate data.'
  }

  $result.Bytes = $bytes
  $result.Source = 'env-base64'
  $result.HasPassword = $true
  return $result
}

function Test-HasCodeSigningEku {
  param([Parameter(Mandatory = $true)][System.Security.Cryptography.X509Certificates.X509Certificate2]$Cert)

  foreach ($ext in $Cert.Extensions) {
    if ($ext -is [System.Security.Cryptography.X509Certificates.X509EnhancedKeyUsageExtension]) {
      foreach ($oid in $ext.EnhancedKeyUsages) {
        if ($oid.Value -eq $script:CodeSigningEkuOid) {
          return $true
        }
      }
      return $false
    }
  }
  return $false
}

function Test-KeyUsageAllowsDigitalSignature {
  param([Parameter(Mandatory = $true)][System.Security.Cryptography.X509Certificates.X509Certificate2]$Cert)

  $found = $false
  foreach ($ext in $Cert.Extensions) {
    if ($ext -is [System.Security.Cryptography.X509Certificates.X509KeyUsageExtension]) {
      $found = $true
      $required = [System.Security.Cryptography.X509Certificates.X509KeyUsageFlags]::DigitalSignature
      if (($ext.KeyUsages -band $required) -ne $required) {
        return $false
      }
    }
  }
  return $true
}

function Remove-PersistedPrivateKey {
  param([Parameter(Mandatory = $true)][System.Security.Cryptography.X509Certificates.X509Certificate2]$Cert)

  if (-not $Cert.HasPrivateKey) { return }

  # Attempt CNG key deletion first (RSA/ECDSA).
  try {
    $rsa = [System.Security.Cryptography.X509Certificates.RSACertificateExtensions]::GetRSAPrivateKey($Cert)
    if ($null -ne $rsa) {
      try {
        if ($rsa -is [System.Security.Cryptography.RSACng]) {
          $rsa.Key.Delete()
          return
        }
        if ($rsa -is [System.Security.Cryptography.RSACryptoServiceProvider]) {
          $rsa.PersistKeyInCsp = $false
          $rsa.Clear()
          return
        }
      } finally {
        $rsa.Dispose()
      }
    }
  } catch {
    # Fall through to ECDSA/legacy CSP cleanup attempts.
  }

  try {
    $ecdsa = [System.Security.Cryptography.X509Certificates.ECDsaCertificateExtensions]::GetECDsaPrivateKey($Cert)
    if ($null -ne $ecdsa) {
      try {
        if ($ecdsa -is [System.Security.Cryptography.ECDsaCng]) {
          $ecdsa.Key.Delete()
          return
        }
      } finally {
        $ecdsa.Dispose()
      }
    }
  } catch {
    # Fall through to legacy PrivateKey property fallback (PowerShell 5.1 / .NET Framework).
  }

  try {
    $legacy = $Cert.PrivateKey
    if ($null -ne $legacy) {
      try {
        if ($legacy -is [System.Security.Cryptography.RSACryptoServiceProvider] -or
            $legacy -is [System.Security.Cryptography.DSACryptoServiceProvider]) {
          $legacy.PersistKeyInCsp = $false
          $legacy.Clear()
        }
      } finally {
        $legacy.Dispose()
      }
    }
  } catch {
    Write-Warning 'Could not confirm private key container deletion for temporary signing certificate.'
  }
}

function Import-PfxCertificate {
  param(
    [Parameter(Mandatory = $true)][byte[]]$PfxBytes,
    [Parameter(Mandatory = $true)][System.Security.SecureString]$Password,
    [switch]$PersistForExternalSignTool
  )

  # Never set Exportable so the imported key cannot be re-exported.
  $flags = [System.Security.Cryptography.X509Certificates.X509KeyStorageFlags]::UserKeySet
  if ($PersistForExternalSignTool) {
    $flags = $flags -bor [System.Security.Cryptography.X509Certificates.X509KeyStorageFlags]::PersistKeySet
  }

  try {
    $cert = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2($PfxBytes, $Password, $flags)
    return $cert
  } catch {
    # Do not rethrow raw exception message in case a provider echoes sensitive input.
    throw 'Failed to import PFX certificate container. Verify PFX integrity and password.'
  }
}

function Inspect-SigningCertificate {
  param(
    [Parameter(Mandatory = $true)][System.Security.Cryptography.X509Certificates.X509Certificate2]$Cert
  )

  if (-not $Cert.HasPrivateKey) {
    throw 'PFX certificate container does not include a usable private key.'
  }

  $subject = $Cert.Subject
  $issuer = $Cert.Issuer
  $thumbprint = $Cert.Thumbprint
  if ([string]::IsNullOrWhiteSpace($subject)) {
    throw 'Signing certificate Subject is empty or not inspectable.'
  }
  if ([string]::IsNullOrWhiteSpace($issuer)) {
    throw 'Signing certificate Issuer is empty or not inspectable.'
  }
  if ([string]::IsNullOrWhiteSpace($thumbprint)) {
    throw 'Signing certificate Thumbprint is empty or not inspectable.'
  }

  $nowUtc = [DateTime]::UtcNow
  $notBeforeUtc = $Cert.NotBefore.ToUniversalTime()
  $notAfterUtc = $Cert.NotAfter.ToUniversalTime()
  if ($notBeforeUtc -gt $nowUtc) {
    throw "Signing certificate is not yet valid (NotBefore=$($notBeforeUtc.ToString('u')))."
  }
  if ($notAfterUtc -lt $nowUtc) {
    throw "Signing certificate has expired (NotAfter=$($notAfterUtc.ToString('u')))."
  }

  if (-not (Test-HasCodeSigningEku -Cert $Cert)) {
    throw "Signing certificate lacks the required Code Signing EKU ($($script:CodeSigningEkuOid))."
  }
  if (-not (Test-KeyUsageAllowsDigitalSignature -Cert $Cert)) {
    throw 'Signing certificate Key Usage does not allow DigitalSignature.'
  }

  $chain = New-Object System.Security.Cryptography.X509Certificates.X509Chain
  $chainIssues = @()
  $chainTrusted = $false
  try {
    $chain.ChainPolicy.RevocationMode = [System.Security.Cryptography.X509Certificates.X509RevocationMode]::Online
    $chain.ChainPolicy.RevocationFlag = [System.Security.Cryptography.X509Certificates.X509RevocationFlag]::ExcludeRoot
    $chain.ChainPolicy.UrlRetrievalTimeout = [TimeSpan]::FromSeconds(10)
    $chain.ChainPolicy.VerificationFlags = [System.Security.Cryptography.X509Certificates.X509VerificationFlags]::NoFlag
    # Explicitly attach Code Signing application policy to chain validation.
    [void]$chain.ChainPolicy.ApplicationPolicy.Add((New-Object System.Security.Cryptography.Oid($script:CodeSigningEkuOid)))

    $chainTrusted = $chain.Build($Cert)
    if ($null -ne $chain.ChainStatus) {
      foreach ($st in $chain.ChainStatus) {
        if ($st.Status -ne [System.Security.Cryptography.X509Certificates.X509ChainStatusFlags]::NoError) {
          $info = ([string]$st.StatusInformation).Trim()
          $chainIssues += "$($st.Status): $info"
        }
      }
    }
    if ($chainIssues.Count -gt 0) {
      $chainTrusted = $false
    }
  } finally {
    $chain.Reset()
  }

  Write-Host "Certificate inspection (thumbprint=$thumbprint):"
  Write-Host "  Subject:         $subject"
  Write-Host "  Issuer:          $issuer"
  Write-Host "  HasPrivateKey:   $($Cert.HasPrivateKey)"
  Write-Host "  CodeSigningEKU:  True ($($script:CodeSigningEkuOid))"
  Write-Host "  ValidFrom (UTC): $($notBeforeUtc.ToString('u'))"
  Write-Host "  ValidUntil(UTC): $($notAfterUtc.ToString('u'))"
  Write-Host "  ChainTrusted:    $chainTrusted"
  if ($chainIssues.Count -gt 0) {
    Write-Host '  ChainStatus:'
    foreach ($issue in $chainIssues) {
      Write-Host "    - $issue"
    }
  } else {
    Write-Host '  ChainStatus:     NoError'
  }

  return [PSCustomObject]@{
    Thumbprint   = $thumbprint
    Subject      = $subject
    Issuer       = $issuer
    ChainTrusted = $chainTrusted
    ChainIssues  = $chainIssues
  }
}

function Verify-SignatureWithPolicy {
  param(
    [Parameter(Mandatory = $true)][string]$SignTool,
    [Parameter(Mandatory = $true)][string]$Target
  )

  if (-not (Test-Path -LiteralPath $Target -PathType Leaf)) {
    throw "Cannot verify missing file: $Target"
  }

  $sig = Get-AuthenticodeSignature -LiteralPath $Target
  Write-Host "Signature check for $([System.IO.Path]::GetFileName($Target)): Status=$($sig.Status)"
  if ($sig.Status -ne [System.Management.Automation.SignatureStatus]::Valid) {
    throw "Authenticode signature invalid for '$Target' (Status=$($sig.Status): $($sig.StatusMessage))."
  }
  if ($null -eq $sig.SignerCertificate) {
    throw "Missing signer certificate metadata for '$Target'."
  }
  $nowUtc = [DateTime]::UtcNow
  $notBeforeUtc = $sig.SignerCertificate.NotBefore.ToUniversalTime()
  $notAfterUtc = $sig.SignerCertificate.NotAfter.ToUniversalTime()
  if ($notAfterUtc -lt $nowUtc -or $notBeforeUtc -gt $nowUtc) {
    throw "Signer certificate validity period is invalid for '$Target' (NotBefore=$($notBeforeUtc.ToString('u')), NotAfter=$($notAfterUtc.ToString('u')))."
  }
  if (-not (Test-HasCodeSigningEku -Cert $sig.SignerCertificate)) {
    throw "Signer certificate on '$Target' lacks required Code Signing EKU ($($script:CodeSigningEkuOid))."
  }
  if ($null -eq $sig.TimeStamperCertificate) {
    throw "Missing RFC 3161 timestamp counter-signature on '$Target'."
  }

  Write-Host "  Subject:    $($sig.SignerCertificate.Subject)"
  Write-Host "  Issuer:     $($sig.SignerCertificate.Issuer)"
  Write-Host "  Thumbprint: $($sig.SignerCertificate.Thumbprint)"
  Write-Host "  ValidUntil: $($notAfterUtc.ToString('u'))"
  Write-Host "  Timestamper:$($sig.TimeStamperCertificate.Subject)"

  $verifyRes = Invoke-NativeCommand -FilePath $SignTool -Arguments @('verify', '/pa', '/all', '/v', $Target)
  foreach ($line in $verifyRes.Lines) {
    Write-Host $line
  }
  if ($verifyRes.ExitCode -ne 0) {
    throw "signtool verify /pa /all /v failed for '$Target' (exit code $($verifyRes.ExitCode))."
  }
  $joined = $verifyRes.Output
  if ($joined -match 'Hash of file \(sha1\)' -or ($joined -match 'Digest Algorithm:\s*SHA1\b' -and $joined -notmatch 'Digest Algorithm:\s*SHA256\b')) {
    throw "Refusing weak SHA-1 Authenticode signature digest on '$Target'; SHA-256 is required."
  }
}

function Sign-SingleFileByThumbprint {
  param(
    [Parameter(Mandatory = $true)][string]$SignTool,
    [Parameter(Mandatory = $true)][string]$Target,
    [Parameter(Mandatory = $true)][string]$Thumbprint,
    [Parameter(Mandatory = $true)][string]$TsUrl
  )

  if (-not (Test-Path -LiteralPath $Target -PathType Leaf)) {
    throw "Cannot sign missing file: $Target"
  }

  # Sign strictly by thumbprint from CurrentUser\My — never pass /p <password> on the CLI.
  $signArgs = @(
    'sign',
    '/fd', 'SHA256',
    '/td', 'SHA256',
    '/tr', $TsUrl,
    '/s', 'My',
    '/sha1', $Thumbprint,
    $Target
  )

  Write-Host "Signing $([System.IO.Path]::GetFileName($Target)) (SHA-256 + RFC 3161 via CurrentUser\My thumbprint)..."
  $signRes = Invoke-NativeCommand -FilePath $SignTool -Arguments $signArgs
  foreach ($line in $signRes.Lines) {
    Write-Host $line
  }
  if ($signRes.ExitCode -ne 0) {
    throw "signtool sign failed for '$Target' (exit code $($signRes.ExitCode))."
  }
  Verify-SignatureWithPolicy -SignTool $SignTool -Target $Target
}

$pfxData = $null
$securePassword = $null
$inspectCert = $null
$cert = $null
$store = $null
$storeCert = $null
$existingMatches = $null
$persistedKeyCreated = $false
$importedToStore = $false
try {
  $signTool = Resolve-SignTool
  if ($Mode -eq 'verify-file') {
    if ([string]::IsNullOrWhiteSpace($FilePath)) {
      throw '-FilePath is required for verify-file mode.'
    }
    Verify-SignatureWithPolicy -SignTool $signTool -Target ([System.IO.Path]::GetFullPath($FilePath))
    exit 0
  }

  $validatedTsUrl = Assert-ValidTimestampUrl -Url $TimestampUrl
  $signTargets = @()
  if ($Mode -eq 'sign-file') {
    if ([string]::IsNullOrWhiteSpace($FilePath)) {
      throw '-FilePath is required for sign-file mode.'
    }
    $resolvedFile = [System.IO.Path]::GetFullPath($FilePath)
    if (-not (Test-Path -LiteralPath $resolvedFile -PathType Leaf)) {
      throw "Cannot sign missing file: $resolvedFile"
    }
    $signTargets = @($resolvedFile)
  } elseif ($Mode -eq 'sign-release-dir') {
    if ([string]::IsNullOrWhiteSpace($ReleaseDir)) {
      throw '-ReleaseDir is required for sign-release-dir mode.'
    }
    $dir = [System.IO.Path]::GetFullPath($ReleaseDir)
    # Sign dependent engine DLL before host executable; verify each artifact immediately.
    foreach ($name in @('celestial_mail_engine.dll', 'celestial_mail.exe')) {
      $target = Join-Path $dir $name
      if (-not (Test-Path -LiteralPath $target -PathType Leaf)) {
        throw "Required release binary missing before signing: $target"
      }
      $signTargets += $target
    }
  }

  $pfxData = Read-SigningPfxBytes
  if ($null -eq $pfxData) {
    $msg = 'Windows Authenticode signing certificate is not configured (set WINDOWS_SIGNING_CERT_PFX_BASE64 and WINDOWS_SIGNING_CERT_PASSWORD).'
    if ($RequireSigning) {
      throw $msg
    }
    Write-Warning "$msg Continuing without signing because -RequireSigning was not specified."
    exit 0
  }

  $securePassword = ConvertTo-SecurePassword -Plain $(if ($pfxData.HasPassword) { $env:WINDOWS_SIGNING_CERT_PASSWORD } else { '' })
  # Always inspect PFX without PersistKeySet first so invalid certs never leak key containers.
  $inspectCert = Import-PfxCertificate -PfxBytes $pfxData.Bytes -Password $securePassword
  $inspection = Inspect-SigningCertificate -Cert $inspectCert

  if ($Mode -eq 'check-config') {
    if (-not $inspection.ChainTrusted) {
      $chainSummary = if ($inspection.ChainIssues.Count -gt 0) { $inspection.ChainIssues -join '; ' } else { 'unknown chain failure' }
      $untrustedMsg = "Certificate imported and structurally valid, but its chain is NOT trusted ($chainSummary). Do not treat this certificate as production-ready."
      if ($RequireSigning) {
        throw $untrustedMsg
      }
      Write-Warning $untrustedMsg
      exit 0
    }
    Write-Host "Authenticode signing configuration validated (signtool=$signTool, timestamp=$validatedTsUrl, chain=trusted)."
    exit 0
  }

  if (-not $inspection.ChainTrusted) {
    $chainSummary = if ($inspection.ChainIssues.Count -gt 0) { $inspection.ChainIssues -join '; ' } else { 'unknown chain failure' }
    Write-Warning "Certificate chain is NOT trusted ($chainSummary); signing will fail verification unless the root is trusted on this machine."
  }

  # Open CurrentUser\My BEFORE importing with PersistKeySet so we never create a
  # persisted private-key container when the thumbprint already exists or store open fails.
  $store = Open-TargetCertStore
  $existingMatches = $store.Certificates.Find(
    [System.Security.Cryptography.X509Certificates.X509FindType]::FindByThumbprint,
    $inspection.Thumbprint,
    $false
  )
  if ($existingMatches.Count -eq 0) {
    $cert = Import-PfxCertificate -PfxBytes $pfxData.Bytes -Password $securePassword -PersistForExternalSignTool
    $persistedKeyCreated = $true
    $store.Add($cert)
    $importedToStore = $true
    $storeCert = $cert
  } else {
    if (-not $existingMatches[0].HasPrivateKey) {
      throw "Certificate thumbprint $($inspection.Thumbprint) already exists in CurrentUser\My without a usable private key; refusing to overwrite or delete the pre-existing entry."
    }
    Write-Host "Certificate thumbprint $($inspection.Thumbprint) was already present in CurrentUser\My; skipping persisted import and preserving existing entry."
  }

  foreach ($target in $signTargets) {
    Sign-SingleFileByThumbprint -SignTool $signTool -Target $target -Thumbprint $inspection.Thumbprint -TsUrl $validatedTsUrl
  }
} finally {
  if ($importedToStore -and $null -ne $store -and $null -ne $storeCert) {
    try {
      $store.Remove($storeCert)
    } catch {
      Write-Warning 'Failed removing temporary signing certificate from CurrentUser\My.'
    }
  }
  if ($null -ne $existingMatches) {
    foreach ($ec in $existingMatches) {
      try { $ec.Dispose() } catch {}
    }
  }
  if ($null -ne $store) {
    try { $store.Close() } catch {}
    try { $store.Dispose() } catch {}
  }
  if ($null -ne $cert) {
    if ($persistedKeyCreated) {
      Remove-PersistedPrivateKey -Cert $cert
    }
    try { $cert.Reset() } catch {}
    try { $cert.Dispose() } catch {}
  }
  if ($null -ne $inspectCert) {
    try { $inspectCert.Reset() } catch {}
    try { $inspectCert.Dispose() } catch {}
  }
  if ($null -ne $pfxData -and $null -ne $pfxData.Bytes) {
    [Array]::Clear($pfxData.Bytes, 0, $pfxData.Bytes.Length)
  }
  if ($null -ne $securePassword) {
    try { $securePassword.Dispose() } catch {}
  }
}
