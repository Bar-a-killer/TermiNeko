$ErrorActionPreference = "Stop"

if (-not $IsWindows -and $env:OS -ne "Windows_NT") {
    throw "Run this build on Windows."
}

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    if ($env:NEKO_VISIT_SERVICE -and -not $env:NEKO_VISIT_SERVICE.StartsWith('wss://')) {
        throw "Invalid public visit service address."
    }
    # NEKO_VISIT_SERVICE is baked into the executable at compile time.
    cargo build --release --locked --features desktop --bin neko-visit
    if ($LASTEXITCODE -ne 0) { throw "Windows executable build failed." }

    New-Item -ItemType Directory -Force dist | Out-Null
    $output = Join-Path $repoRoot 'dist/TermiNeko.exe'
    Copy-Item -Force (Join-Path $repoRoot 'target/release/neko-visit.exe') $output
    # Read the first icon through the Windows shell before the executable has ever run.
    Add-Type -AssemblyName System.Drawing
    $actual = [System.Drawing.Icon]::ExtractAssociatedIcon($output)
    $iconPath = Join-Path $repoRoot 'assets/cat.ico'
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
