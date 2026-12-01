$ErrorActionPreference='Stop'
$ProjectRoot=Split-Path -Parent $PSScriptRoot
Push-Location $ProjectRoot
try {
    & npm.cmd run build
    if($LASTEXITCODE -ne 0){throw 'Frontend build failed'}
    & (Join-Path $PSScriptRoot 'Collect-Licenses.ps1')
} finally {Pop-Location}
