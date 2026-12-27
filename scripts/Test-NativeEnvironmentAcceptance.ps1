[CmdletBinding()]
param(
    [ValidateSet('Prepare','Start','Stop','Interrupt')][string]$Action = 'Prepare',
    [string]$Root,
    [string]$WslHome = '\\wsl.localhost\Ubuntu\home\kdm'
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$target = [IO.Path]::GetFullPath((Join-Path $repo 'src-tauri\target'))
if (-not $Root) { $Root = Join-Path $target ('native-acceptance-' + [guid]::NewGuid().ToString('N')) }
$Root = [IO.Path]::GetFullPath($Root)
if (-not $Root.StartsWith($target + '\', [StringComparison]::OrdinalIgnoreCase) -or
    -not (Split-Path $Root -Leaf).StartsWith('native-acceptance-')) { throw 'Use a dedicated native-acceptance-* directory under this repository target.' }
$manifestPath = Join-Path $Root 'native-acceptance.json'
$marker = Join-Path $Root '.acceptance-owned'

function Assert-OwnedRoot {
    if (-not (Test-Path -LiteralPath $marker) -or [IO.File]::ReadAllText($marker) -ne 'cc-switch-native-acceptance-v1') { throw 'Acceptance ownership marker missing.' }
}

function Assert-IsolatedBinary([string]$Executable) {
    $stampPath = Join-Path (Split-Path $Executable -Parent) 'cc-switch.local-build.json'
    if (-not (Test-Path -LiteralPath $stampPath)) { throw 'Run Build-WindowsLocal.ps1 first: isolated executable build stamp missing.' }
    $stamp = Get-Content -LiteralPath $stampPath -Raw | ConvertFrom-Json
    if (-not $stamp.embeddedRenderer -or -not $stamp.nativeAcceptance -or
        $stamp.sha256 -ne (Get-FileHash -LiteralPath $Executable -Algorithm SHA256).Hash) {
        throw 'The executable does not match a complete build with native acceptance isolation.'
    }
    return $stamp.sha256
}

function Invoke-Fixture([string]$Name, $Manifest) {
    $env:CC_SWITCH_TEST_HOME = $Root
    $env:CC_SWITCH_ACCEPTANCE_ROOT = $Root
    $env:CC_SWITCH_ACCEPTANCE_WSL_ROOT = $Manifest.wslRoot
    $env:CC_SWITCH_ENVIRONMENTS_PREVIEW = '1'
    & $Manifest.testExe --exact $Name --ignored --test-threads=1
    if ($LASTEXITCODE -ne 0) { throw 'Native acceptance fixture failed.' }
}

if ($Action -eq 'Prepare') {
    if (Test-Path -LiteralPath $Root) { throw 'Prepare requires a fresh directory.' }
    $testExe = Get-ChildItem -LiteralPath (Join-Path $target 'release\deps') -Filter 'cc_switch_lib-*.exe' | Sort-Object LastWriteTime -Descending | Select-Object -First 1
    $release = Join-Path $target 'release\cc-switch.exe'
    if (-not $testExe -or -not (Test-Path -LiteralPath $release)) { throw 'Build the native tests and complete desktop EXE first.' }
    $null = Assert-IsolatedBinary $release
    New-Item -ItemType Directory -Path $Root | Out-Null
    [IO.File]::WriteAllText($marker, 'cc-switch-native-acceptance-v1', [Text.UTF8Encoding]::new($false))
    $suffix = (Split-Path $Root -Leaf).Substring('native-acceptance-'.Length)
    $manifest = [ordered]@{
        root = $Root
        wslRoot = Join-Path $WslHome ('.brimdeck-environment-tests-acceptance-' + $suffix)
        testExe = $testExe.FullName
        sourceExe = $release
        appExe = Join-Path $Root 'app\cc-switch.exe'
        processId = $null
        processStarted = $null
        debuggingPort = $null
    }
    Invoke-Fixture 'native_acceptance_fixture::native_acceptance_seed' $manifest
    $manifest | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $manifestPath -Encoding utf8
    [pscustomobject]@{root=$Root; wslRoot=$manifest.wslRoot; prepared=$true}
    exit
}

Assert-OwnedRoot
$manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
if ($manifest.root -ne $Root -or [IO.Path]::GetFullPath($manifest.appExe) -ne (Join-Path $Root 'app\cc-switch.exe')) { throw 'Acceptance manifest points outside its owned directory.' }
$running = if ($manifest.processId) { Get-Process -Id $manifest.processId -ErrorAction SilentlyContinue } else { $null }
if ($running) {
    # PowerShell 7 may deserialize an ISO JSON string as DateTime. Compare the
    # actual instant, not its locale-dependent string conversion.
    $recordedStart = if ($manifest.processStarted -is [DateTime]) {
        $manifest.processStarted.ToUniversalTime()
    } else {
        [DateTime]::Parse($manifest.processStarted, [Globalization.CultureInfo]::InvariantCulture, [Globalization.DateTimeStyles]::RoundtripKind).ToUniversalTime()
    }
    if ($running.Path -ne $manifest.appExe -or $running.StartTime.ToUniversalTime().Ticks -ne $recordedStart.Ticks) { throw 'Process identity does not match this acceptance instance.' }
}

switch ($Action) {
    'Start' {
        if ($running) { throw 'This acceptance instance is already running.' }
        $sourceHash = Assert-IsolatedBinary $manifest.sourceExe
        New-Item -ItemType Directory -Path (Split-Path $manifest.appExe -Parent) -Force | Out-Null
        Copy-Item -LiteralPath $manifest.sourceExe -Destination $manifest.appExe -Force
        if ((Get-FileHash -LiteralPath $manifest.appExe -Algorithm SHA256).Hash -ne $sourceHash) { throw 'The executable changed during copy; acceptance instance not started.' }
        $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
        $listener.Start()
        $manifest.debuggingPort = $listener.LocalEndpoint.Port
        $listener.Stop()
        $env:CC_SWITCH_TEST_HOME = $Root
        if (Test-Path -LiteralPath (Join-Path (Split-Path $manifest.appExe -Parent) 'relay-profile.json')) {
            Remove-Item Env:CC_SWITCH_ENVIRONMENTS_PREVIEW -ErrorAction SilentlyContinue
        } else { $env:CC_SWITCH_ENVIRONMENTS_PREVIEW = '1' }
        $env:CC_SWITCH_NATIVE_ACCEPTANCE = '1'
        $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-address=127.0.0.1 --remote-debugging-port=' + $manifest.debuggingPort
        $process = Start-Process -FilePath $manifest.appExe -WorkingDirectory $Root -WindowStyle Hidden -PassThru -RedirectStandardOutput (Join-Path $Root 'stdout.log') -RedirectStandardError (Join-Path $Root 'stderr.log')
        $manifest.processId = $process.Id
        $manifest.processStarted = $process.StartTime.ToUniversalTime().ToString('o')
        $manifest | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $manifestPath -Encoding utf8
        [pscustomobject]@{root=$Root; processId=$process.Id; cdp=('http://127.0.0.1:' + $manifest.debuggingPort)}
    }
    'Stop' {
        # Prefer native IPC exit during acceptance; this is an explicit cleanup
        # fallback, and can stop only the copied process in the owned fixture.
        if ($running) { Stop-Process -Id $running.Id -Force -ErrorAction Stop }
        $manifest.processId = $null
        $manifest.processStarted = $null
        $manifest | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $manifestPath -Encoding utf8
        [pscustomobject]@{root=$Root; stopped=$true}
    }
    'Interrupt' {
        if ($running) { throw 'Exit the isolated desktop before creating an interrupted transaction.' }
        Invoke-Fixture 'native_acceptance_fixture::native_acceptance_interrupt' $manifest
        [pscustomobject]@{root=$Root; interruptedFixturePrepared=$true}
    }
}
