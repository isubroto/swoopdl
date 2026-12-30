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
$manifestVersion = '1.28.0'
$package = ([xml](Get-Content -LiteralPath "$PSScriptRoot/sdl.wxs" -Raw)).Wix.Package
$upgradeCode = ([guid]::Parse($package.UpgradeCode)).ToString('B').ToUpperInvariant()
$repositoryUrl = "https://github.com/$Repository"
$releaseUrl = "$repositoryUrl/releases/tag/$Tag"
$installerUrl = "$repositoryUrl/releases/download/$Tag/Swoopdl-$version-x64.msi"
$hash = $InstallerSha256.ToUpperInvariant()
$arm64Installer = if ($Arm64InstallerSha256) {
  $arm64Hash = $Arm64InstallerSha256.ToUpperInvariant()
  @"
  - Architecture: arm64
    MinimumOSVersion: 10.0.22000.0
    InstallerUrl: $repositoryUrl/releases/download/$Tag/Swoopdl-$version-windows-arm64.msi
    InstallerSha256: '$arm64Hash'
"@
}

New-Item -ItemType Directory -Path $OutputDirectory -Force | Out-Null
Set-Content -LiteralPath (Join-Path $OutputDirectory "$id.yaml") -Encoding utf8NoBOM -Value @"
# yaml-language-server: `$schema=https://aka.ms/winget-manifest.version.$manifestVersion.schema.json

PackageIdentifier: $id
PackageVersion: $version
DefaultLocale: en-US
ManifestType: version
ManifestVersion: $manifestVersion
"@
Set-Content -LiteralPath (Join-Path $OutputDirectory "$id.installer.yaml") -Encoding utf8NoBOM -Value @"
# yaml-language-server: `$schema=https://aka.ms/winget-manifest.installer.$manifestVersion.schema.json

PackageIdentifier: $id
PackageVersion: $version
InstallerType: msi
Scope: machine
MinimumOSVersion: 10.0.0.0
AppsAndFeaturesEntries:
  - DisplayName: $($package.Name)
    Publisher: $($package.Manufacturer)
    UpgradeCode: '$upgradeCode'
Installers:
  - Architecture: x64
    InstallerUrl: $installerUrl
    InstallerSha256: '$hash'
$arm64Installer
ManifestType: installer
ManifestVersion: $manifestVersion
"@
Set-Content -LiteralPath (Join-Path $OutputDirectory "$id.locale.en-US.yaml") -Encoding utf8NoBOM -Value @"
# yaml-language-server: `$schema=https://aka.ms/winget-manifest.defaultLocale.$manifestVersion.schema.json

PackageIdentifier: $id
PackageVersion: $version
PackageLocale: en-US
Publisher: $($package.Manufacturer)
PublisherSupportUrl: $repositoryUrl/issues
PackageName: $($package.Name)
PackageUrl: $repositoryUrl
License: GPL-3.0-or-later
LicenseUrl: $repositoryUrl/blob/$Tag/LICENSE
ShortDescription: Download manager with browser integration, segmented downloads, and resume support.
ReleaseNotesUrl: $releaseUrl
ManifestType: defaultLocale
ManifestVersion: $manifestVersion
"@
