# Run after build.ps1 with PowerShell 7 and the .NET 8 runtime.
# Package the plain release ZIP so the MSI inherits the signed binaries and matching VC runtime.
param(
    [ValidateSet('x64', 'arm64')][string]$Architecture = 'x64',
    [string]$CertificateThumbprint
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot\..\..").Path
$version = [regex]::Match((Get-Content "$root\Cargo.toml" -Raw), '(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"').Groups[1].Value
if (!$version) { throw 'Missing workspace version.' }
$dist = "$root\target\dist"
$suffix = if ($Architecture -eq 'arm64') { 'windows-arm64' } else { 'x64' }
$base = "Swoopdl-$version-$suffix"
$sums = if ($Architecture -eq 'arm64') { 'SHA256SUMS-windows-arm64.txt' } else { 'SHA256SUMS.txt' }
$zip = "$dist\$base.zip"
$digest = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
if ((Get-Content "$dist\$sums") -notcontains "$digest  $base.zip") {
    throw "Release ZIP checksum mismatch. Run build.ps1 -Architecture $Architecture first."
}

# Use a project-local copy of the WiX CLI without requiring a global SDK or tool install.
$tool = "$root\target\msi-tools"
New-Item -ItemType Directory -Force $tool | Out-Null
$archive = "$tool\wix.4.0.6.zip"
if (!(Test-Path $archive)) {
    Invoke-WebRequest 'https://api.nuget.org/v3-flatcontainer/wix/4.0.6/wix.4.0.6.nupkg' -OutFile $archive
}
if ((Get-FileHash $archive -Algorithm SHA256).Hash -ne 'A94DD42AE1FB56B32DA180E2173CEDA4F0D10B4C8871C5EE59ECB502131A1EB6') {
    throw 'WiX package checksum mismatch.'
}
$work = Join-Path "$root\target" "msi-$([guid]::NewGuid())"
New-Item -ItemType Directory $work | Out-Null
try {
    Expand-Archive -LiteralPath $archive -DestinationPath "$work\wix"
    Expand-Archive -LiteralPath $zip -DestinationPath $work
    $payload = "$work\$base"
    foreach ($file in 'swoopdl.exe','swoopdl-cli.exe','swoopdl-mcp.exe','swoopdl-nmhost.exe','vcruntime140.dll','LICENSE.txt','ATTRIBUTION.txt','extension\install-local.ps1') {
        if (!(Test-Path -LiteralPath "$payload\$file" -PathType Leaf)) { throw "Missing $file" }
    }
    if (Test-Path "$payload\data") { throw 'Portable payload cannot be installed system-wide.' }
    # Distinguish an MSI installation from the plain ZIP during future update checks.
    Set-Content -LiteralPath "$payload\swoopdl.msi-installed" -Value $version -Encoding ascii
    # One key path per component. WiX derives stable component GUIDs from the target paths.
    $directories = @{ $payload = 'INSTALLFOLDER' }
    $tree = [Text.StringBuilder]::new()
    $components = [Text.StringBuilder]::new()
    foreach ($dir in Get-ChildItem $payload -Recurse -Directory | Sort-Object FullName) {
        $parent = $directories[$dir.Parent.FullName]
        $id = "Dir$($directories.Count)"
        $directories[$dir.FullName] = $id
        $name = [Security.SecurityElement]::Escape($dir.Name)
        [void]$tree.AppendLine("<DirectoryRef Id=""$parent""><Directory Id=""$id"" Name=""$name""/></DirectoryRef>")
    }
    $files = @{}
    foreach ($file in Get-ChildItem $payload -Recurse -File | Sort-Object FullName) {
        $dir = $directories[$file.DirectoryName]
        $id = if ($file.FullName -eq "$payload\swoopdl.exe") { 'MainExe' } else { "File$($files.Count)" }
        $files[$id] = $file.FullName
        $source = [Security.SecurityElement]::Escape($file.FullName)
        [void]$components.AppendLine("<Component Directory=""$dir"" Guid=""*""><File Id=""$id"" Source=""$source"" KeyPath=""yes""/></Component>")
    }
    $source = Get-Content "$PSScriptRoot\sdl.wxs" -Raw
    $source.Replace('<!-- directories -->', $tree.ToString()).Replace('<!-- files -->', $components.ToString()) |
        Set-Content "$work\sdl.wxs" -Encoding utf8
    $msi = "$work\$base.msi"
    $wix = "$work\wix\tools\net6.0\any\wix.dll"
    $icon = "$root\crates\app\assets\icons\app\sdl.ico"
    dotnet --roll-forward Major $wix build "$work\sdl.wxs" -arch $Architecture -d "Version=$version" -d "AppIcon=$icon" -o $msi
    if ($LASTEXITCODE) { throw 'WiX build failed.' }
    if ($CertificateThumbprint) {
        $sign = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" |
            Sort-Object FullName -Descending | Select-Object -First 1
        if (!$sign) { throw 'Windows SDK SignTool required.' }
        & $sign.FullName sign /fd sha256 /sha1 $CertificateThumbprint $msi
        if ($LASTEXITCODE) { throw 'MSI signing failed.' }
    }
    # Check the embedded cabinet, including the signed programs, before publishing the file locally.
    dotnet --roll-forward Major $wix msi decompile $msi -x "$work\verify" -o "$work\verify.wxs"
    if ($LASTEXITCODE) { throw 'MSI extraction failed.' }
    $extracted = @(Get-ChildItem "$work\verify\File" -File)
    if ($extracted.Count -ne $files.Count) { throw 'Unexpected MSI file count.' }
    foreach ($entry in $extracted) {
        $expected = Get-FileHash -LiteralPath $files[$entry.Name] -Algorithm SHA256
        if ($expected.Hash -ne (Get-FileHash -LiteralPath $entry.FullName -Algorithm SHA256).Hash) {
            throw "MSI payload mismatch for $($expected.Path)"
        }
    }
    Copy-Item -LiteralPath $msi -Destination $dist -Force
    $hash = (Get-FileHash -LiteralPath $msi -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $base.msi" | Set-Content "$dist\$base.msi.sha256" -Encoding ascii
    Write-Output "$dist\$base.msi ($($files.Count) verified files)"
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force
}
