[CmdletBinding()]
param(
    [string]$RustupHome = 'D:\Code\Worker\.brimdeck-tools\rustup',
    [string]$CargoHome = 'D:\Code\Worker\.brimdeck-tools\cargo',
    [string]$WslTestRoot,
    [string]$TestFilter = 'environment',
    [switch]$Check
)
$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path $PSScriptRoot -Parent
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vsRoot = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $vsRoot) { throw 'MSVC Build Tools are required.' }
$devCmd = Join-Path $vsRoot 'Common7\Tools\VsDevCmd.bat'
$devEnvironment = & cmd.exe /d /c ('call "' + $devCmd + '" -no_logo -arch=x64 -host_arch=x64 >nul && set')
if ($LASTEXITCODE -ne 0) { throw 'VsDevCmd failed.' }
foreach ($line in $devEnvironment) {
    if ($line -match '^([^=]+)=(.*)$') {
        [Environment]::SetEnvironmentVariable($matches[1], $matches[2], 'Process')
    }
}
$env:RUSTUP_HOME = $RustupHome
$env:CARGO_HOME = $CargoHome
$env:PATH = (Join-Path $CargoHome 'bin') + ';' + $env:PATH
$env:CC_SWITCH_TEST_HOME = Join-Path $repoRoot 'src-tauri\target\execution-environment-test-home'
$testArgs = @('--test-threads=4')
if ($WslTestRoot) {
    # The test creates and removes only a fresh tempfile child of this root.
    # Source-level validation also requires a WSL share under a user's home.
    $leaf = Split-Path $WslTestRoot -Leaf
    if (-not $leaf.StartsWith('.brimdeck-environment-tests')) {
        throw 'Use a dedicated .brimdeck-environment-tests* directory inside the WSL home.'
    }
    $env:CC_SWITCH_TEST_WSL_ROOT = $WslTestRoot
    $testArgs += '--include-ignored'
}
Push-Location $repoRoot
try {
    # Reuse the complete app's release dependency cache. Optimizing thousands
    # of unrelated upstream unit tests dominates compile time, so compile the
    # test application itself at opt-level 0. Product release settings stay in
    # Cargo.toml and Build-WindowsLocal.ps1.
    if ($Check) {
        & (Join-Path $CargoHome 'bin\cargo.exe') '+1.95.0-x86_64-pc-windows-msvc' check --locked --release --config 'profile.release.package.cc-switch.opt-level=0' --config 'profile.release.package.cc-switch.codegen-units=64' --manifest-path src-tauri/Cargo.toml --lib --tests
    } else {
        & (Join-Path $CargoHome 'bin\cargo.exe') '+1.95.0-x86_64-pc-windows-msvc' test --locked --release --config 'profile.release.package.cc-switch.opt-level=0' --config 'profile.release.package.cc-switch.codegen-units=64' --manifest-path src-tauri/Cargo.toml --lib $TestFilter -- @testArgs
    }
    if ($LASTEXITCODE -ne 0) { throw 'Execution-environment tests failed.' }
}
finally { Pop-Location }
