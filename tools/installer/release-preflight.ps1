# Run before building release artifacts. Treat only an explicit 404 as a missing release.
param([switch]$BuildOnly)
$ErrorActionPreference = 'Stop'
$version = [regex]::Match((Get-Content Cargo.toml -Raw), '(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"').Groups[1].Value
if (!$version) { throw 'Cargo.toml must contain a release version such as 0.1.9.' }
$tag = "v$version"
if ($env:GITHUB_REF -like 'refs/tags/*' -and $env:GITHUB_REF -cne "refs/tags/$tag") {
  throw "The selected tag must match Cargo.toml ($tag)."
}
if ($BuildOnly) {
  "tag=$tag" >> $env:GITHUB_OUTPUT
  'build=true' >> $env:GITHUB_OUTPUT
  exit 0
}
$release = Invoke-WebRequest -SkipHttpErrorCheck -TimeoutSec 30 `
  -Uri "$env:GITHUB_API_URL/repos/$env:GITHUB_REPOSITORY/releases/tags/$tag" `
  -Headers @{ Authorization = "Bearer $env:GH_TOKEN"; Accept = 'application/vnd.github+json' }
switch ([int]$release.StatusCode) {
  200 {
    "Release $tag already exists. Skipping the build and publication jobs."
    'build=false' >> $env:GITHUB_OUTPUT
  }
  404 {
    $existing = git rev-parse --verify --quiet "refs/tags/$tag^{commit}"
    $tagStatus = $LASTEXITCODE
    if ($tagStatus -notin 0, 1) { throw "Could not inspect the Git tag $tag (exit $tagStatus)." }
    if ($tagStatus -eq 0 -and $existing -ne $env:GITHUB_SHA) {
      throw "Tag $tag already points to $existing. Run the workflow on that tag or bump Cargo.toml."
    }
    "tag=$tag" >> $env:GITHUB_OUTPUT
    'build=true' >> $env:GITHUB_OUTPUT
  }
  default { throw "Could not check release $tag (HTTP $($release.StatusCode))." }
}

# The Actions pwsh wrapper propagates LASTEXITCODE. A missing Git tag is expected for a new release.
exit 0
