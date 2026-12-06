#Requires -Version 5.1
[CmdletBinding()]
param(
    [string]$Version = "",
    [string]$Prefix = (Join-Path $env:LOCALAPPDATA "dorn-bin"),
    [string]$FromDir = "",
    [string]$Repo = "dorn-project/dorn"
)

$ErrorActionPreference = "Stop"

$arch = if (${env:ProgramFiles(Arm)}) { "ARM64" } else { $env:PROCESSOR_ARCHITEW6432 }
if (-not $arch) {
    $arch = $env:PROCESSOR_ARCHITECTURE
}
switch ($arch) {
    "AMD64" { $target = "x86_64-pc-windows-msvc" }
    "ARM64" { $target = "aarch64-pc-windows-msvc" }
    default { throw "Unsupported Windows architecture: '$arch'. Dorn requires x64 or ARM64." }
}

if (-not $Version) {
    if ($FromDir) {
        throw "-Version is required when using -FromDir."
    }
    $release = Invoke-RestMethod -UseBasicParsing -Uri "https://api.github.com/repos/$Repo/releases/latest"
    $Version = $release.tag_name
}

if ($Version -cnotmatch '^v?(?<number>[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?)$') {
    throw "Invalid release version: '$Version'."
}
$verNoV = $Matches.number
$tag = "v$verNoV"
$pkg = "dorn-$verNoV-$target"
$archive = "$pkg.zip"

$tmpDir = Join-Path ([IO.Path]::GetTempPath()) ("dorn-install-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $tmpDir | Out-Null

try {
    $archivePath = Join-Path $tmpDir $archive
    $sumsPath = Join-Path $tmpDir "SHA256SUMS.txt"

    if ($FromDir) {
        Copy-Item -LiteralPath (Join-Path $FromDir $archive) $archivePath
        Copy-Item -LiteralPath (Join-Path $FromDir "SHA256SUMS.txt") $sumsPath
    } else {
        $baseUrl = "https://github.com/$Repo/releases/download/$tag"
        Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/$archive" -OutFile $archivePath
        Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/SHA256SUMS.txt" -OutFile $sumsPath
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
