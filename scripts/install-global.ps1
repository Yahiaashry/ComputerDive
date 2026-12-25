# Installs ComputerDive globally into ~/.gemini/config/plugins/computerdive
# so ANY user can invoke `/computerdive` across every Antigravity workspace.
$ErrorActionPreference = "Stop"

$ProjectRoot = Split-Path -Parent $PSScriptRoot
$SourcePlugin = Join-Path $ProjectRoot ".agents\plugins\computerdive"
$ReleaseBin = Join-Path $ProjectRoot "target\release\computerdive.exe"
$BuildScript = Join-Path $ProjectRoot "scripts\build-release.ps1"

$TargetRoot = Join-Path $HOME ".gemini\config\plugins\computerdive"
$TargetBinDir = Join-Path $TargetRoot "bin"
$TargetBin = Join-Path $TargetBinDir "computerdive.exe"

if (-not (Test-Path $SourcePlugin)) {
    throw "Plugin source not found at $SourcePlugin"
}

# 1. Build the Rust release binary automatically if it does not exist yet
if (-not (Test-Path $ReleaseBin)) {
    Write-Host "Release binary not found. Building computerdive.exe in release mode..." -ForegroundColor Cyan
    & $BuildScript
    if (-not (Test-Path $ReleaseBin)) {
        throw "Failed to build $ReleaseBin"
    }
}

# 2. Copy plugin bundle (skills, rules, manifest, logo)
New-Item -ItemType Directory -Force -Path $TargetRoot | Out-Null
New-Item -ItemType Directory -Force -Path $TargetBinDir | Out-Null
Copy-Item -Path (Join-Path $SourcePlugin "*") -Destination $TargetRoot -Recurse -Force

# 3. Copy standalone Rust executable into the plugin directory (self-contained)
Copy-Item -Path $ReleaseBin -Destination $TargetBin -Force

# 4. Generate portable mcp_config.json pointing to THIS machine's installed binary
$BinForwardSlash = $TargetBin -replace '\\', '/'
$McpConfig = @{
    mcpServers = @{
        computerdive = @{
            command = $BinForwardSlash
            args    = @("serve")
            env     = @{
                COMPUTERDIVE_OVERLAY                 = "true"
                COMPUTERDIVE_FAILSAFE                = "true"
                COMPUTERDIVE_ALLOW_DANGEROUS_HOTKEYS = "false"
                COMPUTERDIVE_MAX_WIDTH               = "1024"
                COMPUTERDIVE_IMAGE_FORMAT            = "jpeg"
                COMPUTERDIVE_JPEG_QUALITY            = "75"
                COMPUTERDIVE_COMPACT_RESPONSES       = "true"
                COMPUTERDIVE_SKIP_UNCHANGED          = "true"
            }
        }
    }
} | ConvertTo-Json -Depth 5

Set-Content -Path (Join-Path $TargetRoot "mcp_config.json") -Value $McpConfig -Encoding UTF8

Write-Host ""
Write-Host "ComputerDive installed globally for Antigravity!" -ForegroundColor Green
Write-Host "  Plugin:     $TargetRoot"
Write-Host "  Executable: $TargetBin"
Write-Host ""
Write-Host "Next steps:" -ForegroundColor Cyan
Write-Host "  1. Open Antigravity -> Plugins / Customizations and confirm 'Computerdive' is enabled."
Write-Host "  2. In any chat, type /computerdive followed by your desktop task!"
