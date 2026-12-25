# Fork release (rs-x86-64v3): sync with upstream first, then build ONLY Meitou.Game
# (viewer/tools have no fork changes; the Game publish already carries all
# Meitou.* dependency DLLs) plus meitou_perf.dll built for x86-64-v3, zip it
# and publish a GitHub release v<base>-rs-x86-64v3 (prerelease, never Latest).
# Usage: .\scripts\build-fork-release.ps1 [-BaseVersion 0.48.0] [-Token <PAT>]
# Token: -Token, $env:GH_TOKEN/$env:GITHUB_TOKEN, or the token in origin's URL.
param(
    [string]$BaseVersion = "",
    [string]$Token = "",
    [string]$Rid = "win-x64"
)
$ErrorActionPreference = "Stop"
$Repo = Split-Path -Parent $PSScriptRoot
if (Test-Path 'C:\Program Files\Git\bin\git.exe') { $env:Path = 'C:\Program Files\Git\bin;' + $env:Path }

# 1. Sync with upstream before building; refuse to build on a dirty tree.
& (Join-Path $PSScriptRoot "sync-upstream.ps1")
if ($LASTEXITCODE -ne 0) { throw "upstream sync failed" }

# 2. Version: upstream base (latest v* tag) + -rs-x86-64v3.
if (-not $BaseVersion) {
    $tag = git -C $Repo tag -l "v[0-9]*" --sort=-v:refname | Select-Object -First 1
    if (-not $tag) { throw "no upstream v* tag" }
    $BaseVersion = $tag.TrimStart('v')
}
if ($BaseVersion -notmatch '^[0-9]+(\.[0-9]+){1,3}$') { throw "bad base version '$BaseVersion'" }
$Version = "$BaseVersion-rs-x86-64v3"
if (git -C $Repo tag -l "v$Version") { throw "tag v$Version already exists" }
$lines = Get-Content (Join-Path $Repo "CHANGELOG.md")
$start = [Array]::IndexOf($lines, "## v$BaseVersion")
if ($start -lt 0) { throw "CHANGELOG.md has no '## v$BaseVersion' section" }
$end = $start + 1
while ($end -lt $lines.Count -and -not $lines[$end].StartsWith('## ')) { $end++ }
$section = if ($end -gt $start + 1) { ($lines[($start + 1)..($end - 1)] -join "`n").Trim() } else { '' }
if (-not $section) { throw "CHANGELOG.md's '## v$BaseVersion' section is empty" }
$notes = "## v$Version`n`nFork build of upstream v$BaseVersion with the native accelerator (meitou_perf) built for x86-64-v3 (AVX2/BMI2/FMA).`n`n$section"

# 3. Native accelerator, x86-64-v3 only.
$env:RUSTFLAGS = "-C target-cpu=x86-64-v3"
cargo build --release --manifest-path (Join-Path $Repo "native\meitou_perf\Cargo.toml")
if ($LASTEXITCODE -ne 0) { throw "meitou_perf build failed" }

# 4. Meitou.Game only, self-contained.
$numeric = $BaseVersion
$commit = git -C $Repo rev-parse --short HEAD
$stage = Join-Path $Repo "out\Meitou-$Version-$Rid"
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
dotnet publish (Join-Path $Repo "src\Meitou.Game\Meitou.Game.csproj") -c Release -r $Rid --self-contained true `
    -p:DebugType=embedded -p:Version=$numeric -p:InformationalVersion=$Version -p:BuildGitTag="v$Version" -p:BuildGitCommit=$commit -o $stage
if ($LASTEXITCODE -ne 0) { throw "dotnet publish failed" }
Copy-Item (Join-Path $Repo "native\meitou_perf\target\release\meitou_perf.dll") (Join-Path $stage "meitou_perf.dll") -Force

# 5. Zip.
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zipPath = Join-Path $Repo "out\Meitou-$Version-$Rid.zip"
if (Test-Path $zipPath) { Remove-Item $zipPath -Force }
[IO.Compression.ZipFile]::CreateFromDirectory((Resolve-Path $stage), $zipPath, [IO.Compression.CompressionLevel]::Optimal, $true)
Write-Host "release   $zipPath"

# 6. Tag and publish via the GitHub API (no gh CLI needed).
if (-not $Token) { $Token = $env:GH_TOKEN; if (-not $Token) { $Token = $env:GITHUB_TOKEN } }
if (-not $Token) {
    $url = git -C $Repo remote get-url origin
    if ($url -match 'https://[^:]+:([^@]+)@') { $Token = $Matches[1] }
}
if (-not $Token) { throw "no GitHub token (set -Token or GH_TOKEN)" }
$headers = @{ Authorization = "Bearer $Token"; Accept = "application/vnd.github+json" }
$fullCommit = git -C $Repo rev-parse HEAD
git -C $Repo tag "v$Version" $fullCommit
git -C $Repo push origin "v$Version"
$release = Invoke-RestMethod -Method Post -Uri "https://api.github.com/repos/Ultracaine/MeitouClient/releases" -Headers $headers `
    -Body (@{ tag_name = "v$Version"; name = "Meitou $Version"; body = $notes; prerelease = $true; draft = $false; target_commitish = $fullCommit } | ConvertTo-Json)
$assetName = Split-Path $zipPath -Leaf
$uploadUrl = $release.upload_url.Replace('{?name,label}', '')
# Invoke-RestMethod cannot parse uploads.github.com URLs here; curl uploads the asset.
& curl.exe -s -X POST -H "Authorization: Bearer $Token" -H "Accept: application/vnd.github+json" `
    -H "Content-Type: application/octet-stream" --data-binary "@$zipPath" "${uploadUrl}?name=$assetName"
if ($LASTEXITCODE -ne 0) { throw "asset upload failed" }
Write-Host "published  v$Version  https://github.com/Ultracaine/MeitouClient/releases/tag/v$Version"
