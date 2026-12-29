# Install the signing identity in the runner's user store. Only its thumbprint leaves this step.
$ErrorActionPreference = 'Stop'
$store = 'Cert:\CurrentUser\My'
$signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" |
  Sort-Object FullName -Descending | Select-Object -First 1
if (!$signtool) { throw 'Windows SDK SignTool was not found.' }

if ($env:PFX) {
  $pfx = Join-Path $env:RUNNER_TEMP "swoopdl-$([guid]::NewGuid()).pfx"
  try {
    [IO.File]::WriteAllBytes($pfx, [Convert]::FromBase64String($env:PFX))
    $password = if ($env:PASSWORD) { ConvertTo-SecureString $env:PASSWORD -AsPlainText -Force }
    $parameters = @{ FilePath = $pfx }
    if ($password) { $parameters.Password = $password }
    $subjects = (Get-PfxData @parameters).EndEntityCertificates.Subject
    if ($subjects -match '\b(?:Ahmed\s+Nefzaoui|anefzaoui)\b') {
      throw 'CODESIGN_PFX_BASE64 contains the former publisher certificate. Replace it before signing Swoopdl.'
    }
    $cert = @(Import-PfxCertificate @parameters -CertStoreLocation $store | Where-Object HasPrivateKey)
    if ($cert.Count -ne 1) { throw 'The signing PFX must contain one certificate with a private key.' }
    $cert = $cert[0]
  } finally {
    if (Test-Path -LiteralPath $pfx) { Remove-Item -LiteralPath $pfx -Force }
  }
} else {
  $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject 'CN=Swoopdl (Self-Signed)' `
    -CertStoreLocation $store -HashAlgorithm SHA256 -KeyAlgorithm RSA -KeyLength 3072 `
    -KeyExportPolicy NonExportable -NotAfter (Get-Date).AddYears(1)
  Write-Warning 'Using a self-signed certificate. Windows does not trust it by default.'
}

# Preserve timestamping for a supplied certificate. The temporary self-signed identity needs no external service.
$timestamp = if ($env:PFX) { ' /tr http://timestamp.digicert.com /td sha256' } else { '' }
"thumbprint=$($cert.Thumbprint)" >> $env:GITHUB_OUTPUT
"command=`"$($signtool.FullName)`" sign /fd sha256 /sha1 $($cert.Thumbprint)$timestamp `$f" >> $env:GITHUB_OUTPUT
