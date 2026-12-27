[CmdletBinding()]
param(
    [string]$RustupHome = 'D:\Code\Worker\.brimdeck-tools\rustup',
    [string]$CargoHome = 'D:\Code\Worker\.brimdeck-tools\cargo',
    [switch]$PrepareFrontend,
    [switch]$Bundle
)
$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path $PSScriptRoot -Parent
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
if (-not (Test-Path -LiteralPath $vswhere)) { throw 'Visual Studio Installer / vswhere was not found.' }
$vsRoot = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $vsRoot) { throw 'Install Desktop development with C++, MSVC v143 x64/x86, and a Windows SDK first.' }
$devCmd = Join-Path $vsRoot 'Common7\Tools\VsDevCmd.bat'
$command = 'call "' + $devCmd + '" -no_logo -arch=x64 -host_arch=x64 >nul && set'
$devEnvironment = & cmd.exe /d /c $command
if ($LASTEXITCODE -ne 0) { throw 'VsDevCmd failed.' }
foreach ($line in $devEnvironment) {
    if ($line -match '^([^=]+)=(.*)$') { [Environment]::SetEnvironmentVariable($matches[1], $matches[2], 'Process') }
}
$env:RUSTUP_HOME = $RustupHome
$env:CARGO_HOME = $CargoHome
$env:PATH = (Join-Path $CargoHome 'bin') + ';' + $env:PATH
$cargo = Join-Path $CargoHome 'bin\cargo.exe'
if (-not (Test-Path -LiteralPath $cargo)) { throw 'Cargo was not found in the specified tool directory.' }
$toolchain = '1.95.0-x86_64-pc-windows-msvc'
if ((Get-Content (Join-Path $repoRoot 'rust-toolchain.toml') -Raw) -notmatch 'channel\s*=\s*"1\.95"') {
    throw 'The project Rust version changed. Review and update the local build script before continuing.'
}
Get-Command cl.exe, link.exe, rc.exe -ErrorAction Stop | Select-Object Name, Source
Write-Output ('Windows SDK: ' + $env:WindowsSDKVersion)
Push-Location $repoRoot
try {
    if ($PrepareFrontend) {
        corepack pnpm@10.12.3 install --frozen-lockfile
        if ($LASTEXITCODE -ne 0) { throw 'Frontend dependency installation failed.' }
        corepack pnpm@10.12.3 run typecheck
        if ($LASTEXITCODE -ne 0) { throw 'Frontend typecheck failed.' }
        corepack pnpm@10.12.3 run build:renderer
        if ($LASTEXITCODE -ne 0) { throw 'Frontend build failed.' }
    }
    if (-not (Test-Path -LiteralPath 'dist\index.html')) { throw 'Build the frontend first, or pass -PrepareFrontend.' }
    # A standalone desktop must embed frontendDist. Without custom-protocol,
    # even a release Cargo build targets devUrl and needs a Vite server.
    & $cargo "+$toolchain" build --locked --release --features tauri/custom-protocol --manifest-path src-tauri/Cargo.toml --bin cc-switch
    if ($LASTEXITCODE -ne 0) { throw 'Complete desktop executable build failed.' }
    $executable = Join-Path $repoRoot 'src-tauri\target\release\cc-switch.exe'
    if (-not (Test-Path -LiteralPath $executable)) { throw 'Expected executable was not generated.' }
    # The acceptance launcher must never accidentally run an older executable
    # which ignores its isolation variables and forwards to the daily instance.
    $acceptanceSource = Get-Content -LiteralPath (Join-Path $repoRoot 'src-tauri\src\lib.rs') -Raw
    [ordered]@{
        sha256 = (Get-FileHash -LiteralPath $executable -Algorithm SHA256).Hash
        embeddedRenderer = $true
        nativeAcceptance = $acceptanceSource.Contains('execution_environment::acceptance::configure')
    } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $repoRoot 'src-tauri\target\release\cc-switch.local-build.json') -Encoding utf8
    Get-Item -LiteralPath $executable | Select-Object FullName, Length, LastWriteTime
    if ($Bundle) {
        # Local installers are not official updater releases and require no signing secret.
        $config = Join-Path $repoRoot 'src-tauri\target\local-bundle-config.json'
        [IO.File]::WriteAllText($config, '{"bundle":{"createUpdaterArtifacts":false}}', [Text.UTF8Encoding]::new($false))
        corepack pnpm@10.12.3 exec tauri bundle --bundles msi --config $config --no-sign --no-binary-patching --ci
        if ($LASTEXITCODE -ne 0) { throw 'Local MSI packaging failed.' }
        Get-ChildItem -LiteralPath 'src-tauri\target\release\bundle\msi' -Filter '*.msi' | Select-Object FullName, Length
    }
}
finally { Pop-Location }
