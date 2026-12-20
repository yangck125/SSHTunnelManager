# Builds SSHTunnelManager.exe natively on Windows (x64, MSVC toolchain).
# Rust is installed into .isolated-env\ inside the repository; nothing is added to PATH
# or the user profile. Requires Visual Studio Build Tools with the "Desktop development
# with C++" workload (for link.exe and the Windows SDK).
#
#   powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$Root = Split-Path -Parent $PSScriptRoot
$Iso = Join-Path $Root '.isolated-env'
$env:RUSTUP_HOME = Join-Path $Iso 'rustup'
$env:CARGO_HOME = Join-Path $Iso 'cargo'
$env:CARGO_TARGET_DIR = Join-Path $Root 'target'
$env:PATH = (Join-Path $env:CARGO_HOME 'bin') + ';' + $env:PATH
$Target = 'x86_64-pc-windows-msvc'
New-Item -ItemType Directory -Force -Path $Iso, (Join-Path $Root 'dist') | Out-Null

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs = if (Test-Path $vswhere) {
    & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
}
if (-not $vs) {
    throw 'Visual Studio Build Tools with the "Desktop development with C++" workload is required: https://visualstudio.microsoft.com/visual-cpp-build-tools/'
}

Write-Host '==> [1/3] Preparing isolated Rust toolchain...'
if (-not (Test-Path (Join-Path $env:CARGO_HOME 'bin\rustup.exe'))) {
    $init = Join-Path $Iso 'rustup-init.exe'
    Invoke-WebRequest -Uri 'https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe' -OutFile $init
    & $init -y --no-modify-path --profile minimal --default-toolchain stable --default-host $Target
    if ($LASTEXITCODE -ne 0) { throw 'rustup-init failed' }
    Remove-Item $init
}

Push-Location $Root
try {
    Write-Host '==> [2/3] Running unit tests...'
    cargo test --release --quiet --target $Target
    if ($LASTEXITCODE -ne 0) { throw 'tests failed' }

    Write-Host '==> [3/3] Building release executable...'
    cargo build --release --target $Target
    if ($LASTEXITCODE -ne 0) { throw 'build failed' }

    $exe = Join-Path $Root 'dist\SSHTunnelManager.exe'
    Copy-Item (Join-Path $Root "target\$Target\release\SSHTunnelManager.exe") $exe -Force
    Write-Host ''
    Write-Host ("Build complete: {0} ({1:N1} MB)" -f $exe, ((Get-Item $exe).Length / 1MB))
}
finally {
    Pop-Location
}
