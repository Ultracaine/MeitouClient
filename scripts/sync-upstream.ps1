# Syncs this fork's master with upstream (VlcekM/MeitouClient) by rebasing
# local commits onto upstream/master, then pushes. Safe: refuses to run on a
# dirty tree and aborts the rebase on conflict, leaving the tree untouched.
# Usage: .\scripts\sync-upstream.ps1 [-Push:$false] [-UpstreamUrl <url>]
param(
    [bool]$Push = $true,
    [string]$UpstreamUrl = 'https://github.com/VlcekM/MeitouClient.git'
)
$ErrorActionPreference = 'Stop'
$Repo = Split-Path -Parent $PSScriptRoot
if (Test-Path 'C:\Program Files\Git\bin\git.exe') {
    $env:Path = 'C:\Program Files\Git\bin;' + $env:Path
}
git -C $Repo status --porcelain | Where-Object { $_ } | ForEach-Object {
    Write-Error "Dirty working tree: $_"
}
if (-not (git -C $Repo remote get-url upstream 2>$null)) {
    git -C $Repo remote add upstream $UpstreamUrl
}
git -C $Repo fetch upstream
if (git -C $Repo merge-base --is-ancestor upstream/master master) {
    Write-Host 'Already up to date with upstream/master.'
    exit 0
}
git -C $Repo rebase upstream/master
if ($LASTEXITCODE -ne 0) {
    git -C $Repo rebase --abort
    Write-Error 'Rebase conflict: aborted. Resolve manually.'
    exit 1
}
if ($Push) {
    git -C $Repo push --force origin master
}
Write-Host 'Synced: master rebased onto upstream/master.'
