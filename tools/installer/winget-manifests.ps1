param(
  [Parameter(Mandatory)] [ValidatePattern('\Av\d+\.\d+\.\d+\z')] [string]$Tag,
  [Parameter(Mandatory)] [ValidatePattern('\A[A-Za-z0-9-]+/[A-Za-z0-9_.-]+\z')] [string]$Repository,
  [Parameter(Mandatory)] [ValidatePattern('\A[A-Fa-f0-9]{64}\z')] [string]$InstallerSha256,
  [ValidatePattern('\A[A-Fa-f0-9]{64}\z')] [string]$Arm64InstallerSha256,
  [Parameter(Mandatory)] [string]$OutputDirectory
)

$ErrorActionPreference = 'Stop'
$id = 'SubrotoSaha.sdl'
$version = $Tag.Substring(1)
$repositoryUrl = "https://github.com/$Repository"
$releaseUrl = "$repositoryUrl/releases/tag/$Tag"
$installerUrl = "$repositoryUrl/releases/download/$Tag/Swoopdl-$version-x64.msi"
$hash = $InstallerSha256.ToUpperInvariant()
$arm64Installer = if ($Arm64InstallerSha256) {
  $arm64Hash = $Arm64InstallerSha256.ToUpperInvariant()
  @"
  - Architecture: arm64
    Scope: machine
    MinimumOSVersion: 10.0.22000.0
    InstallerUrl: $repositoryUrl/releases/download/$Tag/Swoopdl-$version-windows-arm64.msi
    InstallerSha256: $arm64Hash
"@
}

New-Item -ItemType Directory -Path $OutputDirectory -Force | Out-Null
Set-Content -LiteralPath (Join-Path $OutputDirectory "$id.yaml") -Encoding utf8NoBOM -Value @"
PackageIdentifier: $id
PackageVersion: $version
DefaultLocale: en-US
ManifestType: version
ManifestVersion: 1.6.0
"@
Set-Content -LiteralPath (Join-Path $OutputDirectory "$id.installer.yaml") -Encoding utf8NoBOM -Value @"
PackageIdentifier: $id
PackageVersion: $version
InstallerType: msi
MinimumOSVersion: 10.0.0.0
Installers:
  - Architecture: x64
    Scope: machine
    InstallerUrl: $installerUrl
    InstallerSha256: $hash
$arm64Installer
ManifestType: installer
ManifestVersion: 1.6.0
"@
Set-Content -LiteralPath (Join-Path $OutputDirectory "$id.locale.en-US.yaml") -Encoding utf8NoBOM -Value @"
PackageIdentifier: $id
PackageVersion: $version
PackageLocale: en-US
Publisher: Subroto Saha
PublisherSupportUrl: $repositoryUrl/issues
PackageName: Swoopdl
PackageUrl: $repositoryUrl
License: GPL-3.0-or-later
LicenseUrl: $repositoryUrl/blob/$Tag/LICENSE
ShortDescription: Download manager with browser integration, segmented downloads, and resume support.
ReleaseNotesUrl: $releaseUrl
ManifestType: defaultLocale
ManifestVersion: 1.6.0
"@
