# Yonk installer for Windows (PowerShell 5.1 or 7+).
#
#   irm https://raw.githubusercontent.com/kaiserarg/yonk/main/install.ps1 | iex
#
# Downloads yonk-<target>.zip and SHA256SUMS from a GitHub Release, verifies
# the checksum (refusing to install on a mismatch or a missing entry), installs
# yonk.exe to %LOCALAPPDATA%\yonk\bin and adds that directory to the user PATH.
#
# Environment variables (all optional):
#   YONK_VERSION         latest (default), 0.1.0 or v0.1.0
#   YONK_INSTALL_DIR     install directory (default %LOCALAPPDATA%\yonk\bin)
#   YONK_DOWNLOAD_URL    base URL or local directory holding the assets
#   YONK_TARGET          Rust target triple (default x86_64-pc-windows-msvc)
#   YONK_NO_MODIFY_PATH  set to 1 to leave the user PATH alone
#
# Errors are thrown, never `exit`, so a failure under `iex` does not close the
# caller's shell.

function Install-Yonk {
    [CmdletBinding()]
    param()

    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    $repo = 'kaiserarg/yonk'

    $target = $env:YONK_TARGET
    if (-not $target) {
        # Only an x64 build is released; Windows on ARM runs it under emulation.
        $target = 'x86_64-pc-windows-msvc'
    }
    if ($target -notmatch '^[A-Za-z0-9_.-]+$') { throw "yonk install: invalid target '$target'" }
    $asset = "yonk-$target.zip"

    $version = $env:YONK_VERSION
    if (-not $version) { $version = 'latest' }
    $base = $env:YONK_DOWNLOAD_URL
    if (-not $base) {
        if ($version -eq 'latest') {
            $base = "https://github.com/$repo/releases/latest/download"
        } else {
            $v = $version.TrimStart('v')
            if ($v -notmatch '^[0-9A-Za-z.+-]+$') { throw "yonk install: invalid version '$version'" }
            $base = "https://github.com/$repo/releases/download/v$v"
        }
    }
    $base = $base.TrimEnd('/', '\')

    $dir = $env:YONK_INSTALL_DIR
    if (-not $dir) {
        if (-not $env:LOCALAPPDATA) { throw 'yonk install: LOCALAPPDATA is not set; set YONK_INSTALL_DIR' }
        $dir = Join-Path (Join-Path $env:LOCALAPPDATA 'yonk') 'bin'
    }

    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("yonk-install-" + [System.Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        $zip = Join-Path $tmp $asset
        $sums = Join-Path $tmp 'SHA256SUMS'
        try {
            Get-YonkAsset "$base/$asset" $zip
            Get-YonkAsset "$base/SHA256SUMS" $sums
        } catch {
            # GitHub's "latest" skips betas, so there may be none yet.
            if ($version -ne 'latest' -or $env:YONK_DOWNLOAD_URL) { throw }
            throw "yonk install: found no stable release, or could not download it: set YONK_VERSION to a release listed at https://github.com/$repo/releases ($($_.Exception.Message))"
        }

        # SHA256SUMS lines are "<hex>  <file>" (or "<hex> *<file>").
        $expected = $null
        foreach ($line in Get-Content -LiteralPath $sums) {
            $parts = $line.Trim() -split '\s+', 2
            if ($parts.Count -eq 2 -and $parts[1].TrimStart('*') -eq $asset) {
                $expected = $parts[0].ToLowerInvariant()
                break
            }
        }
        if (-not $expected) { throw "yonk install: no checksum for $asset in SHA256SUMS; refusing to install" }
        if ($expected -notmatch '^[0-9a-f]{64}$') { throw "yonk install: malformed checksum for ${asset}: $expected" }
        $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash.ToLowerInvariant()
        if ($actual -ne $expected) {
            throw "yonk install: checksum mismatch for $asset (expected $expected, got $actual); refusing to install"
        }

        $unpacked = Join-Path $tmp 'unpacked'
        Expand-Archive -LiteralPath $zip -DestinationPath $unpacked -Force
        # yonk.exe at the archive root, or one directory deep (yonk-<target>\yonk.exe).
        $exe = Join-Path $unpacked 'yonk.exe'
        if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {
            $nested = Get-ChildItem -LiteralPath $unpacked -Directory |
                ForEach-Object { Join-Path $_.FullName 'yonk.exe' } |
                Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } |
                Select-Object -First 1
            if (-not $nested) { throw "yonk install: no yonk.exe in $asset" }
            $exe = $nested
        }

        New-Item -ItemType Directory -Path $dir -Force | Out-Null
        # Copy next to the target, then rename over it, so a failed copy never
        # leaves a half-written yonk.exe in place.
        $dest = Join-Path $dir 'yonk.exe'
        $staged = Join-Path $dir ('.yonk.exe.' + [System.Guid]::NewGuid().ToString('N'))
        Copy-Item -LiteralPath $exe -Destination $staged
        try {
            Move-Item -LiteralPath $staged -Destination $dest -Force
        } catch {
            Remove-Item -LiteralPath $staged -Force -ErrorAction SilentlyContinue
            throw "yonk install: could not replace $dest (is yonk running?): $_"
        }
        Write-Host "yonk installed to $dest"

        if ($env:YONK_NO_MODIFY_PATH -ne '1') { Add-YonkToUserPath $dir }
    } finally {
        Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }
    Write-Host 'Next: run `yonk setup` inside a git repository.'
}

function Get-YonkAsset([string]$url, [string]$out) {
    if ($url -match '^[A-Za-z][A-Za-z0-9+.-]*://') {
        if ($url -notmatch '^https://') {
            throw "yonk install: refusing non-HTTPS download $url"
        }
        # Windows PowerShell 5.1 may default to TLS 1.0.
        try {
            [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        } catch { }
        try {
            Invoke-WebRequest -Uri $url -OutFile $out -UseBasicParsing
        } catch {
            throw "yonk install: download failed: $url ($_)"
        }
    } else {
        # A local directory of release assets (tests, mirrors, air-gapped installs).
        if (-not (Test-Path -LiteralPath $url -PathType Leaf)) { throw "yonk install: not found: $url" }
        Copy-Item -LiteralPath $url -Destination $out
    }
}

function Add-YonkToUserPath([string]$dir) {
    $isWin = ($env:OS -eq 'Windows_NT')
    if (-not $isWin) {
        Write-Host "Not on Windows: add $dir to PATH yourself."
        return
    }
    $full = [System.IO.Path]::GetFullPath($dir).TrimEnd('\')
    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    $entries = @()
    if ($userPath) { $entries = $userPath -split ';' | Where-Object { $_ } }
    $present = $entries | Where-Object { $_.TrimEnd('\') -ieq $full }
    if (-not $present) {
        $new = (@($entries) + $full) -join ';'
        [Environment]::SetEnvironmentVariable('Path', $new, 'User')
        Write-Host "Added $full to your user PATH; open a new terminal to use yonk."
    }
    # Make yonk usable in this session too.
    $session = $env:Path -split ';' | Where-Object { $_.TrimEnd('\') -ieq $full }
    if (-not $session) { $env:Path = "$full;$env:Path" }
}

Install-Yonk
