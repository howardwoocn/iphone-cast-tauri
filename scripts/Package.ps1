$ErrorActionPreference='Stop'
$ProjectRoot=Split-Path -Parent $PSScriptRoot
Push-Location $ProjectRoot
try {
    $env:PATH="$env:USERPROFILE\.cargo\bin;$env:PATH"
    & (Join-Path $PSScriptRoot 'Build-Native.ps1')
    # Tauri's beforeBuildCommand builds the frontend and regenerates all notices.
    $SavedTauriConfig=$env:TAURI_CONFIG
    try {
        # Unit tests do not start the receiver. Avoid copying DLLs over a running development receiver.
        $env:TAURI_CONFIG='{"bundle":{"resources":[]}}'
        & cargo test --manifest-path src-tauri\Cargo.toml
        if($LASTEXITCODE -ne 0){throw 'Rust tests failed'}
    } finally {$env:TAURI_CONFIG=$SavedTauriConfig}
    & npm.cmd run tauri -- build
    if($LASTEXITCODE -ne 0){throw 'Tauri package failed'}
    $Output=Join-Path $ProjectRoot 'artifacts'
    New-Item -ItemType Directory -Path $Output -Force | Out-Null
    Copy-Item -Path 'src-tauri\target\release\bundle\nsis\*.exe' -Destination $Output -Force
    & python scripts/package-source.py
    if($LASTEXITCODE -ne 0){throw 'Source archive failed'}
    Write-Host "Installer saved to $Output"
} finally {Pop-Location}
