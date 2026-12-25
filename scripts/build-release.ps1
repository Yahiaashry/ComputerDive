# Builds the optimized Rust release binary of Computerdive (auto-locates VS 2022 vcvars64.bat if needed).
$ErrorActionPreference = "Stop"

$ProjectRoot = Split-Path -Parent $PSScriptRoot
Push-Location $ProjectRoot
try {
    if (Get-Command link.exe -ErrorAction SilentlyContinue) {
        cargo build --release
    } else {
        $vcvars = @(
            "C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat",
            "C:\Program Files\Microsoft Visual Studio\2022\Professional\VC\Auxiliary\Build\vcvars64.bat",
            "C:\Program Files\Microsoft Visual Studio\2022\Enterprise\VC\Auxiliary\Build\vcvars64.bat",
            "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"
        ) | Where-Object { Test-Path $_ } | Select-Object -First 1

        if (-not $vcvars) {
            throw "Visual Studio 2022 vcvars64.bat not found. Run from a Visual Studio Developer Prompt."
        }
        cmd /c "call `"$vcvars`" >nul && cargo build --release"
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
    Write-Host "Built: $ProjectRoot\target\release\computerdive.exe" -ForegroundColor Green
} finally {
    Pop-Location
}
