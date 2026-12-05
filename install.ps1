#Requires -Version 5.1
[CmdletBinding()]
param(
    [string]$Version = "",
    [string]$Prefix = (Join-Path $env:LOCALAPPDATA "dorn-bin"),
    [string]$FromDir = "",
    [string]$Repo = "dorn-project/dorn"
)

$ErrorActionPreference = "Stop"

if (-not [Environment]::Is64BitOperatingSystem) {
    throw "Unsupported architecture: Dorn Windows binaries require x64."
}

$target = "x86_64-pc-windows-msvc"

if (-not $Version) {
    if ($FromDir) {
        throw "-Version is required when using -FromDir."
    }
    $release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest"
    $Version = $release.tag_name
}

$verNoV = $Version.TrimStart("v")
$tag = "v$verNoV"
$pkg = "dorn-$verNoV-$target"
$archive = "$pkg.zip"

$tmpDir = Join-Path ([IO.Path]::GetTempPath()) ("dorn-install-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $tmpDir | Out-Null

try {
    $archivePath = Join-Path $tmpDir $archive
    $sumsPath = Join-Path $tmpDir "SHA256SUMS.txt"

    if ($FromDir) {
        Copy-Item (Join-Path $FromDir $archive) $archivePath
        Copy-Item (Join-Path $FromDir "SHA256SUMS.txt") $sumsPath
    } else {
        $baseUrl = "https://github.com/$Repo/releases/download/$tag"
        Invoke-WebRequest -Uri "$baseUrl/$archive" -OutFile $archivePath
        Invoke-WebRequest -Uri "$baseUrl/SHA256SUMS.txt" -OutFile $sumsPath
    }

    $expected = $null
    foreach ($line in Get-Content $sumsPath) {
        if ($line -match '^([0-9a-fA-F]{64})\s+(.+)$' -and $Matches[2].Trim() -eq $archive) {
            $expected = $Matches[1].ToLowerInvariant()
            break
        }
    }
    if (-not $expected) {
        throw "$archive not found in SHA256SUMS.txt"
    }

    $actual = (Get-FileHash -Path $archivePath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($expected -ne $actual) {
        throw "Checksum mismatch for $archive (expected $expected, got $actual)"
    }

    Expand-Archive -Path $archivePath -DestinationPath $tmpDir -Force
    $binDir = Join-Path $Prefix "bin"
    New-Item -ItemType Directory -Force -Path $binDir | Out-Null
    Copy-Item (Join-Path (Join-Path $tmpDir $pkg) "dorn.exe") (Join-Path $binDir "dorn.exe") -Force

    Write-Host "Installed dorn $verNoV ($target) to $(Join-Path $binDir 'dorn.exe')"
    Write-Host "Add $binDir to your PATH to run 'dorn'."
} finally {
    Remove-Item -Recurse -Force $tmpDir -ErrorAction SilentlyContinue
}
