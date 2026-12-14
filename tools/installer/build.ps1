# Builds the Windows release into target/dist/:
#   Swoopdl-<version>-setup.exe     the installer (tools/installer/sdl.iss)
#   Swoopdl-<version>-portable.zip  the same programs with a `data` folder (portable
#                                                 mode: settings beside the exe, no registry)
#   Swoopdl-<version>-x64.zip       the same programs, data in %APPDATA% as installed
#   ARM64: -windows-arm64-setup.exe, -windows-arm64-portable.zip, -windows-arm64.zip
#   SHA256SUMS.txt (x64) or SHA256SUMS-windows-arm64.txt (ARM64)
# Needs Node.js for extension validation and Inno Setup 6 (ISCC.exe on PATH, in $env:ISCC, or in its default folders).
# Needs the matching Visual Studio C++ redistributable files (via vswhere or VCToolsRedistDir).
# Code signing: set $env:SDL_SIGN_COMMAND to a signtool command line with $f for the file, e.g.
#   signtool sign /fd sha256 /tr http://timestamp.digicert.com /td sha256 /a $f
# Inno Setup then signs the programs (in place, so the zip carries them signed too), the
# installer and its uninstaller.
param(
  [switch]$NoBuild,
  [string]$SignCommand = $env:SDL_SIGN_COMMAND,
  [ValidateSet('x64', 'arm64')][string]$Architecture = 'x64'
)
$ErrorActionPreference = "Stop"
$programs = "swoopdl.exe", "swoopdl-nmhost.exe", "swoopdl-cli.exe", "swoopdl-mcp.exe"
if (-not $PSBoundParameters.ContainsKey('Architecture') -and
    [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -eq 'Arm64') {
  $Architecture = 'arm64'
}
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
foreach ($required in 'LICENSE', 'ATTRIBUTION.md') {
  $requiredPath = Join-Path $root $required
  if (-not (Test-Path -LiteralPath $requiredPath -PathType Leaf) -or (Get-Item -LiteralPath $requiredPath).Length -eq 0) {
    throw "missing required packaging file: $required"
  }
}
$dist = Join-Path $root "target\dist"
$stageRoot = Join-Path $dist "stage-windows-$Architecture"
$bin = Join-Path $root "target\release"

$cargo = Get-Content (Join-Path $root "Cargo.toml") -Raw
$version = [regex]::Match($cargo, '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
if (-not $version) { throw "no version in Cargo.toml" }

$targetArgs = @()
$stageArgs = @{}
$package = "Swoopdl-$version"
$plain = "$package-x64"
$checksums = 'SHA256SUMS.txt'
if ($Architecture -eq 'arm64') {
  $rustTarget = 'aarch64-pc-windows-msvc'
  $targetArgs = @('--target', $rustTarget)
  $stageArgs.Target = $rustTarget
  $bin = Join-Path $root "target\$rustTarget\release"
  $package += '-windows-arm64'
  $plain = $package
  $checksums = 'SHA256SUMS-windows-arm64.txt'
}

if (-not $NoBuild) {
  # The build machine's paths out of the programs (#25): panic locations and debug info say
  # "cargo\..." for cargo's folder and "sdl\..." for this checkout (shorter, and no user name).
  # Encoded flags, as those paths may hold spaces.
  $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
  $env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$cargoHome=cargo" + [char]0x1f + "--remap-path-prefix=$root=sdl"
  try {
    & cargo build --release --locked @targetArgs -p sdl-app -p sdl-nmhost -p sdl-cli -p sdl-mcp
    if ($LASTEXITCODE) { throw "cargo build failed" }
  } finally {
    Remove-Item Env:CARGO_ENCODED_RUSTFLAGS
  }
}

# Stage the offline extension files beside the completed binaries before packaging.
$machine = if ($Architecture -eq 'arm64') { 0xAA64 } else { 0x8664 }
foreach ($exe in $programs) {
  $path = Join-Path $bin $exe
  $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($path))
  try {
    $reader.BaseStream.Position = 0x3c
    $reader.BaseStream.Position = $reader.ReadUInt32()
    if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne $machine) {
      throw "Expected a Windows $Architecture executable: $path"
    }
  } finally {
    $reader.Dispose()
  }
}
& (Join-Path $root "tools\extension\pack.ps1")
& (Join-Path $root "tools\extension\stage-release.ps1") @stageArgs
& node (Join-Path $root "tools\extension\check-pack.mjs") $bin
if ($LASTEXITCODE) { throw "extension package validation failed" }

# The installer's languages (tools/installer/languages.py writes them; committed, so no key needed).
if (-not (Test-Path (Join-Path $PSScriptRoot "languages.iss"))) { throw "run python tools/installer/languages.py first" }

$iscc = @($env:ISCC, (Get-Command ISCC.exe -ErrorAction SilentlyContinue).Source,
  "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:ProgramFiles\Inno Setup 6\ISCC.exe",
  "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe") |
  Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $iscc) { throw "Inno Setup 6 (ISCC.exe) not found" }

# Use the Visual Studio redistributable files for app-local deployment, including in ZIPs.
$redistRoot = $env:VCToolsRedistDir
if (-not $redistRoot) {
  $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
  if (Test-Path -LiteralPath $vswhere -PathType Leaf) {
    $vsInstall = & $vswhere -latest -products '*' -property installationPath
    if ($vsInstall) {
      $redistRoot = Get-ChildItem -LiteralPath (Join-Path $vsInstall 'VC\Redist\MSVC') -Directory -ErrorAction SilentlyContinue |
        Where-Object {
          $_.Name -match '^\d+\.\d+\.\d+(\.\d+)?$' -and
          (Test-Path -LiteralPath (Join-Path $_.FullName $Architecture) -PathType Container)
        } |
        Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1 -ExpandProperty FullName
    }
  }
}
$vcRuntime = if ($redistRoot) {
  Get-ChildItem -LiteralPath (Join-Path $redistRoot $Architecture) -Directory -Filter 'Microsoft.VC14*.CRT' -ErrorAction SilentlyContinue |
    Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName 'vcruntime140.dll') -PathType Leaf } |
    Sort-Object Name -Descending | Select-Object -First 1 -ExpandProperty FullName
}
if (-not $vcRuntime) { throw "Visual C++ $Architecture runtime files not found. Install the Visual Studio C++ Redistributable component or set VCToolsRedistDir." }

New-Item -ItemType Directory -Force $dist | Out-Null
$isccArgs = @("/Qp", "/DAppVersion=$version", "/DVcRuntimeDir=$vcRuntime")
if ($Architecture -eq 'arm64') { $isccArgs += '/DArm64' }
if ($SignCommand) {
  # Inno expands $q after parsing its arguments. Literal quotes split the /S argument.
  $innoSignCommand = $SignCommand.Replace('"', '$q')
  $isccArgs += @("/DSign", "/Ssdlsign=$innoSignCommand")
}
& $iscc @isccArgs (Join-Path $PSScriptRoot "sdl.iss")
if ($LASTEXITCODE) { throw "ISCC failed" }

# The zips: the same programs; the portable one adds a `data` folder next to the exe, which
# switches the app to portable mode. The plain zip keeps its data in %APPDATA% as installed.
function New-Zip([string]$name, [bool]$portable) {
  $stage = Join-Path $stageRoot $name
  if (Test-Path $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
  New-Item -ItemType Directory -Force $stage | Out-Null
  foreach ($exe in $programs) {
    Copy-Item (Join-Path $bin $exe) $stage
  }
  Copy-Item (Join-Path $vcRuntime '*.dll') $stage
  Copy-Item (Join-Path $root "LICENSE") (Join-Path $stage "LICENSE.txt")
  Copy-Item (Join-Path $root "ATTRIBUTION.md") (Join-Path $stage "ATTRIBUTION.txt")
  Copy-Item -LiteralPath (Join-Path $bin "extension") -Destination (Join-Path $stage "extension") -Recurse
  if ($portable) {
    New-Item -ItemType Directory -Force (Join-Path $stage "data") | Out-Null
    Set-Content -Encoding utf8 (Join-Path $stage "data\README.txt") @"
This folder makes Swoopdl portable: the download list and settings are kept
here instead of in your profile, and nothing is written to the registry. Delete the folder to
use the profile instead. Browser add-ons are bundled in the extension folder.
Run its setup helper to register browser integration and approve the local extension.
"@
  }
  $zip = Join-Path $dist "$name.zip"
  if (Test-Path $zip) { Remove-Item -LiteralPath $zip -Force }
  # Freshly copied programs can be held for a moment by an antivirus scan: retry.
  foreach ($try in 1..10) {
    try {
      # Entries under the folder's name, with "/" as zip requires (Windows PowerShell's
      # CreateFromDirectory writes "\", which other systems' tools take as part of the name).
      $base = Split-Path -Parent $stage
      $archive = [System.IO.Compression.ZipFile]::Open($zip, [System.IO.Compression.ZipArchiveMode]::Create)
      try {
        foreach ($f in Get-ChildItem -LiteralPath $stage -Recurse -File | Sort-Object FullName) {
          $entry = $f.FullName.Substring($base.Length).TrimStart('\', '/').Replace('\', '/')
          [void][System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $f.FullName,
            $entry, [System.IO.Compression.CompressionLevel]::Optimal)
        }
      } finally { $archive.Dispose() }
      break
    } catch {
      if (Test-Path $zip) { Remove-Item -LiteralPath $zip -Force }
      if ($try -eq 10) { throw }
      Start-Sleep -Seconds 2
    }
  }
}
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
New-Zip "$package-portable" $true
New-Zip $plain $false
Remove-Item -LiteralPath $stageRoot -Recurse -Force

$files = Get-Item -LiteralPath @(
  (Join-Path $dist "$package-setup.exe")
  (Join-Path $dist "$package-portable.zip")
  (Join-Path $dist "$plain.zip")
)
$files | ForEach-Object { "{0}  {1}" -f (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower(), $_.Name } |
  Set-Content -Encoding ascii (Join-Path $dist $checksums)
$files | ForEach-Object { "{0}  {1:N1} MB" -f $_.Name, ($_.Length / 1MB) }
