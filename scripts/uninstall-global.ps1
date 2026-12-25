# Removes the globally installed Computerdive plugin from ~/.gemini/config/plugins/computerdive
$ErrorActionPreference = "Stop"

$TargetRoot = Join-Path $HOME ".gemini\config\plugins\computerdive"

if (Test-Path $TargetRoot) {
    Remove-Item -Path $TargetRoot -Recurse -Force
    Write-Host "Removed global Computerdive plugin from $TargetRoot" -ForegroundColor Yellow
} else {
    Write-Host "Global Computerdive plugin was not installed at $TargetRoot"
}
