# Builds the release shellf.exe on a Windows PC. Run from anywhere:
#   powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Write-Host 'Rust is not installed (the "cargo" command was not found).'
    Write-Host 'Install it from https://rustup.rs, then open a new terminal and run this script again.'
    exit 1
}

# GPUI compiles its shaders with fxc.exe, which comes with the Windows SDK.
$fxc = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\*\x64\fxc.exe' -ErrorAction SilentlyContinue |
    Sort-Object { [version]$_.Directory.Parent.Name } -Descending |
    Select-Object -First 1
if (-not $fxc) {
    Write-Host 'The shader compiler fxc.exe was not found (it is part of the Windows SDK).'
    Write-Host 'Install Visual Studio 2022 Build Tools with the "Desktop development with C++" workload'
    Write-Host 'and a Windows 11 SDK ticked, then run this script again.'
    exit 1
}
$env:GPUI_FXC_PATH = $fxc.FullName
Write-Host "Using fxc.exe: $($fxc.FullName)"

cargo build --release -p shellf-app
if ($LASTEXITCODE -ne 0) {
    Write-Host 'The build failed; see the messages above.'
    exit $LASTEXITCODE
}

$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
$exe = Resolve-Path (Join-Path $targetDir 'release\shellf.exe')
Write-Host ''
Write-Host "Built: $exe"
