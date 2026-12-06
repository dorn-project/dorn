#Requires -Version 7
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidateSet("x86_64-pc-windows-msvc", "aarch64-pc-windows-msvc")]
    [string]$Target,
    [string]$OutDir = "target/dist"
)

$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true
$OutDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutDir)
$targetDir = if ($env:CARGO_TARGET_DIR) {
    $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($env:CARGO_TARGET_DIR)
} else {
    Join-Path $PSScriptRoot "../target"
}
$tmpDir = New-Item -ItemType Directory (Join-Path ([IO.Path]::GetTempPath()) ("dorn-release-" + [Guid]::NewGuid()))
Push-Location (Join-Path $PSScriptRoot "..")
try {
    $version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches.Groups[1].Value
    cargo rustc --release --locked --target-dir $targetDir --target $Target -p dorn-cli --bin dorn -- -C link-arg=/Brepro
    if ($LASTEXITCODE -ne 0) { throw "cargo rustc failed ($LASTEXITCODE)" }

    $pkg = "dorn-$version-$Target"
    $stage = Join-Path $tmpDir.FullName $pkg
    New-Item -ItemType Directory -Path "$stage/completions" -Force | Out-Null
    New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
    $bin = Join-Path $targetDir "$Target/release/dorn.exe"
    Copy-Item $bin, LICENSE-MIT, LICENSE-APACHE, README.md $stage
    foreach ($pair in @(@("bash","dorn.bash"), @("zsh","dorn.zsh"), @("fish","dorn.fish"), @("powershell","dorn.ps1"), @("elvish","dorn.elv"))) {
        & $bin completions $pair[0] | Set-Content -Encoding utf8 "$stage/completions/$($pair[1])"
        if ($LASTEXITCODE -ne 0) { throw "dorn completions failed ($LASTEXITCODE)" }
    }

    $archive = Join-Path $OutDir "$pkg.zip"
    @'
from pathlib import Path
import sys
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

stage, out = map(Path, sys.argv[1:])
with ZipFile(out, "w") as archive:
    for path in sorted(stage.rglob("*")):
        if path.is_file():
            name = path.relative_to(stage.parent).as_posix()
            archive.writestr(ZipInfo(name), path.read_bytes(), ZIP_DEFLATED, compresslevel=9)
'@ | python - $stage $archive
    if ($LASTEXITCODE -ne 0) { throw "ZIP creation failed ($LASTEXITCODE)" }
    $hash = (Get-FileHash $archive -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $pkg.zip`n" | Set-Content -Encoding ascii -NoNewline "$archive.sha256"
    Get-Content "$OutDir/dorn-*.zip.sha256" -Raw | Set-Content -Encoding ascii -NoNewline "$OutDir/SHA256SUMS.txt"
    Write-Host "Release artifact ready: $archive"
} finally {
    Pop-Location
    Remove-Item -Recurse -Force $tmpDir.FullName
}
