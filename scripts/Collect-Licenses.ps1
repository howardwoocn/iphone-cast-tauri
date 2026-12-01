param([string]$MsysRoot)
$ErrorActionPreference='Stop'
$ProjectRoot=Split-Path -Parent $PSScriptRoot
if(-not $MsysRoot){$MsysRoot=Join-Path $ProjectRoot '.tools\msys64'}
$RuntimeNotices=Join-Path $MsysRoot 'ucrt64\share\licenses'
if(-not (Test-Path -LiteralPath $RuntimeNotices -PathType Container)){
    throw "Missing runtime license sources: $RuntimeNotices. Prepare the MSYS2 build dependencies first."
}
Push-Location $ProjectRoot
try {
    $env:PATH="$env:USERPROFILE\.cargo\bin;$env:PATH"
    # Download locked Windows dependency sources before collecting their notices.
    & cargo fetch --locked --manifest-path src-tauri\Cargo.toml --target x86_64-pc-windows-msvc
    if($LASTEXITCODE -ne 0){throw 'Dependency source download failed'}
    & node scripts/collect-js-licenses.mjs
    if($LASTEXITCODE -ne 0){throw 'JavaScript license collection failed'}
    & python scripts/collect-rust-licenses.py
    if($LASTEXITCODE -ne 0){throw 'Rust license collection failed'}
    $Destination=Join-Path $ProjectRoot 'licenses\runtime'
    New-Item -ItemType Directory -Path $Destination -Force | Out-Null
    Copy-Item -Path (Join-Path $RuntimeNotices '*') -Destination $Destination -Recurse -Force
    Write-Host 'Third-party notices prepared for distribution.'
} finally {Pop-Location}
