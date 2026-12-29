# yonk-worktree.ps1: run once when an orchestrator creates a worktree for an agent.
#
# Windows twin of yonk-worktree.sh. Registers Yonk's merge driver for the
# repository the worktree belongs to (`yonk setup`: `merge.yonk.*` in git
# config and Yonk's block in `.gitattributes`). Idempotent: a second run
# changes nothing. Claims nothing, touches no network, prints exactly one line.
#
# Usage: pwsh -File yonk-worktree.ps1 [DIR]   (DIR defaults to the current directory)
# Env:   YONK_BIN  the yonk executable to run (default: yonk on PATH)
#
# Fails open: if yonk is missing, DIR is not a git repository or setup fails,
# it says so on its one line and exits 0. Set YONK_WORKTREE_STRICT=1 to exit 1.

param([string]$Dir = '.')

$yonk = if ($env:YONK_BIN) { $env:YONK_BIN } else { 'yonk' }

function Skip([string]$Reason) {
    Write-Output "yonk: skipped merge driver setup in $Dir ($Reason)"
    if ($env:YONK_WORKTREE_STRICT -eq '1') { exit 1 }
    exit 0
}

if (-not (Test-Path -LiteralPath $Dir -PathType Container)) { Skip 'no such directory' }
Set-Location -LiteralPath $Dir
$top = git rev-parse --show-toplevel 2>$null
if ($LASTEXITCODE -ne 0 -or -not $top) { Skip 'not a git repository' }
if (-not (Get-Command $yonk -ErrorAction SilentlyContinue)) {
    Skip 'yonk not found; install it with npm i -g yonk-cli or cargo install yonk'
}
Set-Location -LiteralPath $top
& $yonk setup *> $null
if ($LASTEXITCODE -ne 0) { Skip 'yonk setup failed; run it by hand to see why' }
Write-Output "yonk: merge driver ready in $top"
exit 0
