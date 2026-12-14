# Copy the offline extension files beside the completed platform binaries.
param([ValidateSet("aarch64-apple-darwin", "x86_64-apple-darwin", "aarch64-pc-windows-msvc")][string]$Target)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$targetDir = Join-Path $root "target"
$platformDir = if ($Target) { Join-Path $targetDir $Target } else { $targetDir }
$releaseDir = Join-Path $platformDir "release"
$dest = Join-Path $releaseDir "extension"
$bundle = Join-Path $targetDir "extension/bundle"
$archive = Join-Path $targetDir "extension/sdl-local.zip"

# All paths are fixed beneath the workspace except for the allowed Rust target names.
foreach ($dir in @($targetDir, $platformDir, $releaseDir, $dest) | Select-Object -Unique) {
  if ((Test-Path -LiteralPath $dir) -and ((Get-Item -LiteralPath $dir).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw "Unexpected reparse point in extension release output: $dir"
  }
}
$suffix = if ($Target -like '*-windows-msvc' -or (-not $Target -and [Environment]::OSVersion.Platform -eq [PlatformID]::Win32NT)) { ".exe" } else { "" }
foreach ($program in "swoopdl", "swoopdl-nmhost", "swoopdl-cli", "swoopdl-mcp") {
  $path = Join-Path $releaseDir "$program$suffix"
  if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "Release binary missing: $path" }
}
if (-not (Test-Path -LiteralPath $bundle -PathType Container) -or
    -not (Test-Path -LiteralPath $archive -PathType Leaf)) {
  throw "Offline extension package missing. Run tools/extension/pack.ps1 first."
}
if (Test-Path -LiteralPath $dest) { Remove-Item -LiteralPath $dest -Recurse -Force }
Copy-Item -LiteralPath $bundle -Destination $dest -Recurse
Copy-Item -LiteralPath $archive -Destination $dest
"staged $dest (release extension files)"
