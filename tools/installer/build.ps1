# Builds the Windows release into target/dist/:
#   Swoopdl-<version>-setup.exe     the installer (tools/installer/sdl.iss)
#   Swoopdl-<version>-portable.zip  the same programs with a `data` folder (portable
#                                                 mode: settings beside the exe, no registry)
#   Swoopdl-<version>-x64.zip       the same programs, data in %APPDATA% as installed
#   SHA256SUMS.txt
# Needs Node.js for extension validation and Inno Setup 6 (ISCC.exe on PATH, in $env:ISCC, or in its default folders).
# Needs the Visual Studio x64 C++ redistributable files (discovered via vswhere or VCToolsRedistDir).
# Code signing: set $env:SDL_SIGN_COMMAND to a signtool command line with $f for the file, e.g.
#   signtool sign /fd sha256 /tr http://timestamp.digicert.com /td sha256 /a $f
# Inno Setup then signs the programs (in place, so the zip carries them signed too), the
# installer and its uninstaller.
param([switch]$NoBuild, [string]$SignCommand = $env:SDL_SIGN_COMMAND)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
foreach ($required in 'LICENSE', 'ATTRIBUTION.md') {
  $requiredPath = Join-Path $root $required
  if (-not (Test-Path -LiteralPath $requiredPath -PathType Leaf) -or (Get-Item -LiteralPath $requiredPath).Length -eq 0) {
    throw "missing required packaging file: $required"
  }
}
$dist = Join-Path $root "target\dist"
$bin = Join-Path $root "target\release"

$cargo = Get-Content (Join-Path $root "Cargo.toml") -Raw
$version = [regex]::Match($cargo, '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
if (-not $version) { throw "no version in Cargo.toml" }

if (-not $NoBuild) {
  # The build machine's paths out of the programs (#25): panic locations and debug info say
  # "cargo\..." for cargo's folder and "sdl\..." for this checkout (shorter, and no user name).
  # Encoded flags, as those paths may hold spaces.
  $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
  $env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$cargoHome=cargo" + [char]0x1f + "--remap-path-prefix=$root=sdl"
  try {
    & cargo build --release -p sdl-app -p sdl-nmhost -p sdl-cli -p sdl-mcp
    if ($LASTEXITCODE) { throw "cargo build failed" }
  } finally {
    Remove-Item Env:CARGO_ENCODED_RUSTFLAGS
  }
}

# Stage the offline extension files beside the completed binaries before packaging.
& (Join-Path $root "tools\extension\pack.ps1")
& (Join-Path $root "tools\extension\stage-release.ps1")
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
    $vsInstall = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Redist.14.Latest -property installationPath
    if ($vsInstall) {
      $redistRoot = Get-ChildItem -LiteralPath (Join-Path $vsInstall 'VC\Redist\MSVC') -Directory -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -match '^\d+\.\d+\.\d+(\.\d+)?$' } |
        Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1 -ExpandProperty FullName
    }
  }
}
$vcRuntime = if ($redistRoot) {
  Get-ChildItem -LiteralPath (Join-Path $redistRoot 'x64') -Directory -Filter 'Microsoft.VC14*.CRT' -ErrorAction SilentlyContinue |
    Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName 'vcruntime140.dll') -PathType Leaf } |
    Sort-Object Name -Descending | Select-Object -First 1 -ExpandProperty FullName
}
if (-not $vcRuntime) { throw 'Visual C++ x64 runtime files not found. Install the Visual Studio C++ Redistributable component or set VCToolsRedistDir.' }

New-Item -ItemType Directory -Force $dist | Out-Null
$isccArgs = @("/Qp", "/DAppVersion=$version", "/DVcRuntimeDir=$vcRuntime")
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
  $stage = Join-Path $dist "stage\$name"
  if (Test-Path $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
  New-Item -ItemType Directory -Force $stage | Out-Null
  foreach ($exe in "swoopdl.exe", "swoopdl-nmhost.exe", "swoopdl-cli.exe", "swoopdl-mcp.exe") {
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
New-Zip "Swoopdl-$version-portable" $true
New-Zip "Swoopdl-$version-x64" $false
Remove-Item -LiteralPath (Join-Path $dist "stage") -Recurse -Force

$files = Get-ChildItem $dist -File | Where-Object { $_.Name -like "Swoopdl-$version-*" }
$files | ForEach-Object { "{0}  {1}" -f (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower(), $_.Name } |
  Set-Content -Encoding ascii (Join-Path $dist "SHA256SUMS.txt")
$files | ForEach-Object { "{0}  {1:N1} MB" -f $_.Name, ($_.Length / 1MB) }
