$ErrorActionPreference = "Stop"

if (-not $IsWindows -and $env:OS -ne "Windows_NT") {
    throw "Run this build on Windows."
}

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    python -m pip install -e '.[visit]' pyinstaller
    if ($LASTEXITCODE -ne 0) { throw "Dependency installation failed." }

    python -m PyInstaller `
        --noconfirm --clean --onefile --windowed `
        --icon neko_visit/cat.ico --add-data "neko_visit/cat.ico:neko_visit" `
        --splash packaging/splash.png `
        --name TemiNeko-Visit `
        --collect-all aiortc `
        --collect-all av `
        --collect-all llvmlite `
        --collect-all numba `
        --collect-all mss `
        --collect-all websockets `
        packaging/windows_entry.py
    if ($LASTEXITCODE -ne 0) { throw "Windows executable build failed." }

    $output = Join-Path $repoRoot 'dist/TemiNeko-Visit.exe'
    if (-not (Test-Path $output)) { throw "Build finished without creating $output" }
    Write-Host "Built $output"
} finally {
    Pop-Location
}
