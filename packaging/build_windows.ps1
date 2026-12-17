$ErrorActionPreference = "Stop"

if (-not $IsWindows -and $env:OS -ne "Windows_NT") {
    throw "Run this build on Windows."
}

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    python -m pip install -e '.[visit]' pyinstaller
    if ($LASTEXITCODE -ne 0) { throw "Dependency installation failed." }

    $serviceData = @()
    if ($env:NEKO_VISIT_SERVICE) {
        python -c "import os; from neko_visit.crypto import validate_service_url; assert validate_service_url(os.environ['NEKO_VISIT_SERVICE']).startswith('wss://')"
        if ($LASTEXITCODE -ne 0) { throw "Invalid public visit service address." }
        $serviceFile = Join-Path $repoRoot 'build/visit-service.txt'
        New-Item -ItemType Directory -Force (Split-Path -Parent $serviceFile) | Out-Null
        [IO.File]::WriteAllText($serviceFile, $env:NEKO_VISIT_SERVICE)
        $serviceData = @('--add-data', ("${serviceFile}:neko_visit"))
    }

    # Build the pixel kernel once with MSVC instead of shipping the LLVM/JIT toolchain.
    python packaging/build_renderer.py
    if ($LASTEXITCODE -ne 0) { throw "Native cat renderer build failed." }

    python -m PyInstaller `
        --noconfirm --clean --onefile --windowed `
        @serviceData `
        --icon neko_visit/cat.ico --add-data "neko_visit/cat.ico:neko_visit" `
        --splash packaging/splash.png `
        --name TermiNeko `
        --paths build/renderer `
        --hidden-import _temineko_draw `
        --exclude-module neko_terminal._draw `
        --exclude-module numba --exclude-module llvmlite `
        --collect-submodules av --collect-binaries av `
        --hidden-import mss.windows `
        packaging/windows_entry.py
    if ($LASTEXITCODE -ne 0) { throw "Windows executable build failed." }

    $output = Join-Path $repoRoot 'dist/TermiNeko.exe'
    if (-not (Test-Path $output)) { throw "Build finished without creating $output" }
    # Read the first icon through the Windows shell before the executable has ever run.
    Add-Type -AssemblyName System.Drawing
    $actual = [System.Drawing.Icon]::ExtractAssociatedIcon($output)
    $iconPath = Join-Path $repoRoot 'neko_visit/cat.ico'
    $expected = [System.Drawing.Icon]::new($iconPath, $actual.Size)
    $actualBitmap = $actual.ToBitmap()
    $expectedBitmap = $expected.ToBitmap()
    try {
        for ($y = 0; $y -lt $actual.Height; $y++) {
            for ($x = 0; $x -lt $actual.Width; $x++) {
                $pixel = $actualBitmap.GetPixel($x, $y)
                $reference = $expectedBitmap.GetPixel($x, $y)
                # Compositors can round the RGB values of partially transparent edges differently.
                if (($reference.A -eq 255 -and $pixel.ToArgb() -ne $reference.ToArgb()) -or
                    ($reference.A -eq 0 -and $pixel.A -ne 0)) {
                    throw "Windows did not extract the orange cat icon from $output"
                }
            }
        }
    } finally {
        $actualBitmap.Dispose()
        $expectedBitmap.Dispose()
        $actual.Dispose()
        $expected.Dispose()
    }
    Write-Host "Built $output"
} finally {
    Pop-Location
}
