<#
.SYNOPSIS
  Builds a signed Fireplace installer on this PC and publishes it as a release of the public
  repository yotam1001/fireplace-releases, together with the latest.json the updater reads.

.DESCRIPTION
  The same result as the GitHub Actions workflow (.github/workflows/release.yml), for when
  that cannot run (for example before RELEASES_TOKEN exists). Steps:

    1. The working tree must be clean and on master.
    2. The version comes from src-tauri/tauri.conf.json (set it with `npm run version:set x.y.z`
       and commit first); release-notes/<version>.md must exist.
    3. npm test.
    4. `tauri build` with the signing key and its password read from
       %USERPROFILE%\.fireplace-signing\ into environment variables for the build only.
    5. latest.json is written for the updater (platforms windows-x86_64 and windows-x86_64-nsis,
       with the installer's URL and the full text of its .sig).
    6. A release is created in yotam1001/fireplace-releases with the installer, its .sig and
       latest.json, and the tag v<version> is pushed to the source repository.

  -DryRun stops after step 5: nothing is tagged or published.

.EXAMPLE
  npm run release
  npm run release -- -DryRun
#>
param([switch]$DryRun)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$ReleasesRepo = 'yotam1001/fireplace-releases'
$SigningDir = Join-Path $env:USERPROFILE '.fireplace-signing'
$KeyFile = Join-Path $SigningDir 'fireplace-updater.key'
$PasswordFile = Join-Path $SigningDir 'fireplace-updater.key.password'

$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

function Invoke-Checked([string]$what, [scriptblock]$run) {
  & $run
  if ($LASTEXITCODE -ne 0) { throw "$what failed (exit code $LASTEXITCODE)." }
}

# True if a native command succeeds. Its output is discarded, and a failure is an answer,
# not an error (Windows PowerShell would otherwise stop the script on its stderr).
function Test-Native([scriptblock]$run) {
  $saved = $ErrorActionPreference
  $ErrorActionPreference = 'Continue'
  try { & $run *> $null; return ($LASTEXITCODE -eq 0) } finally { $ErrorActionPreference = $saved }
}

# 1. Clean tree on master.
$branch = (git rev-parse --abbrev-ref HEAD).Trim()
if ($branch -ne 'master') { throw "Release from master (this is '$branch')." }
if (git status --porcelain) { throw 'The working tree has uncommitted changes. Commit or stash them first.' }

# 2. Version and notes.
$version = (Get-Content src-tauri/tauri.conf.json -Raw | ConvertFrom-Json).version
$tag = "v$version"
$notesFile = Join-Path $root "release-notes/$version.md"
if (-not (Test-Path $notesFile)) { throw "Write the release notes first: release-notes/$version.md" }
$notes = (Get-Content $notesFile -Raw).Trim()
foreach ($file in 'package.json') {
  $v = (Get-Content $file -Raw | ConvertFrom-Json).version
  if ($v -ne $version) { throw "$file says $v but tauri.conf.json says $version. Run 'npm run version:set $version'." }
}
if (-not $DryRun) {
  if (Test-Native { gh release view $tag -R $ReleasesRepo }) { throw "$tag is already released in $ReleasesRepo." }
  if (git tag --list $tag) { throw "The tag $tag already exists in this repository." }
}
foreach ($f in $KeyFile, $PasswordFile) {
  if (-not (Test-Path $f)) { throw "Signing file missing: $f" }
}
Write-Host "Releasing Fireplace $version" -ForegroundColor Cyan

# 3. Tests.
Invoke-Checked 'npm test' { npm test }

# 4. Signed build. The key and password live in environment variables only while it runs.
try {
  $env:TAURI_SIGNING_PRIVATE_KEY = (Get-Content $KeyFile -Raw).Trim()
  $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = (Get-Content $PasswordFile -Raw).Trim()
  Invoke-Checked 'tauri build' { npx tauri build }
} finally {
  Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY -ErrorAction SilentlyContinue
  Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD -ErrorAction SilentlyContinue
}

$bundle = Join-Path $root 'src-tauri/target/release/bundle/nsis'
$installerName = "Fireplace_${version}_x64-setup.exe"
$installer = Join-Path $bundle $installerName
$signature = "$installer.sig"
foreach ($f in $installer, $signature) {
  if (-not (Test-Path $f)) { throw "The build did not produce $f" }
}

# 5. latest.json, in the format the updater plugin reads (and tauri-action writes).
$sigText = (Get-Content $signature -Raw).Trim()
$url = "https://github.com/$ReleasesRepo/releases/download/$tag/$installerName"
$platform = [ordered]@{ signature = $sigText; url = $url }
$manifest = [ordered]@{
  version   = $version
  notes     = $notes
  pub_date  = (Get-Date).ToUniversalTime().ToString("yyyy-MM-dd'T'HH:mm:ss'Z'")
  platforms = [ordered]@{ 'windows-x86_64' = $platform; 'windows-x86_64-nsis' = $platform }
}
$latest = Join-Path $root 'src-tauri/target/release/bundle/latest.json'
[IO.File]::WriteAllText($latest, ($manifest | ConvertTo-Json -Depth 5), (New-Object Text.UTF8Encoding($false)))
Write-Host "Built $installer"
Write-Host "Wrote $latest"

if ($DryRun) {
  Write-Host 'Dry run: nothing was tagged or published.' -ForegroundColor Yellow
  return
}

# 6. Publish the release, then tag the source. In this order, the workflow the tag starts
#    finds the release already there and does nothing.
Invoke-Checked 'git tag' { git tag -a $tag -m "Fireplace $version" }
Invoke-Checked 'gh release create' {
  gh release create $tag -R $ReleasesRepo --target main --title "Fireplace $version" --notes-file $notesFile $installer $signature $latest
}
Invoke-Checked 'git push tag' { git push origin $tag }
Write-Host "Published https://github.com/$ReleasesRepo/releases/tag/$tag" -ForegroundColor Green
