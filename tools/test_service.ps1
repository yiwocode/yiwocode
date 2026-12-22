# Only use a disposable GitHub-hosted VM. The built-in service identity
# exercises the dispatcher without collecting an interactive user credential.
$ErrorActionPreference = 'Stop'
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:GITHUB_REPOSITORY -ne 'yiwocode/yiwocode' -or
    $env:GITHUB_REF -ne 'refs/heads/main' -or $env:GITHUB_EVENT_NAME -ne 'workflow_dispatch' -or
    $env:GITHUB_WORKFLOW -ne 'Windows service verification') { throw 'Requires the native Windows fixture' }
$Name = 'YiwoCode'
if (Get-Service $Name -ErrorAction SilentlyContinue) { throw 'Unexpected existing service' }
$Root = (New-Item -ItemType Directory -Path (Join-Path $PWD 'build/service-test')).FullName
$Exe = Join-Path $Root 'yiwocoded.exe'
$Data = Join-Path $Root 'state/data'
Copy-Item -LiteralPath 'build/target/x86_64-pc-windows-msvc/release/yiwocoded.exe' -Destination $Exe
$State = New-Item -ItemType Directory -Path (Join-Path $Root 'state')
icacls.exe $Root /grant '*S-1-5-19:(OI)(CI)(RX)'
if ($LASTEXITCODE) { throw 'Cannot grant read access' }
icacls.exe $State.FullName /grant '*S-1-5-19:(OI)(CI)(M)'
if ($LASTEXITCODE) { throw 'Cannot grant fixture access' }
function Invoke-YiwoService([string]$Action) {
    & $Exe service $Action
    if ($LASTEXITCODE) { throw "Service action failed $Action" }
}
$Line = '"' + $Exe + '" --windows-service "--data-dir" "' + $Data + '" "--listen" "127.0.0.1:0"'
$Registered = $false
try {
    sc.exe create $Name binPath= $Line obj= 'NT AUTHORITY\LocalService' DisplayName= 'YiwoCode server (managed)' start= demand
    if ($LASTEXITCODE) { throw 'Fixture registration failed' }
    $Registered = $true
    New-Item -ItemType Directory -Path $Data | Out-Null
    $Denied = & $Exe service enable 2>&1
    if (!$LASTEXITCODE -or ($Denied -join ' ') -notmatch 'Service account must own the data directory' -or
        (Get-Service $Name).StartType -ne 'Manual') { throw 'Expected a data owner rejection' }
    Write-Output 'Foreign owner rejected without enabling startup'
    Remove-Item -LiteralPath $Data
    # Bootstrap the fixture under its own identity before exercising management.
    Start-Service $Name
    (Get-Service $Name).WaitForStatus('Running', [TimeSpan]::FromSeconds(60))
    Invoke-YiwoService stop
    Invoke-YiwoService status
    Invoke-YiwoService enable
    Invoke-YiwoService start
    if (!(Test-Path (Join-Path $Data 'server.ready'))) { throw 'Missing ready listener' }
    Invoke-YiwoService restart
    Invoke-YiwoService stop
    Invoke-YiwoService disable
    Invoke-YiwoService uninstall
    $Registered = $false
    if (Get-Service $Name -ErrorAction SilentlyContinue) { throw 'Registration remained' }
    if (!(Test-Path (Join-Path $Data 'yiwocode.sqlite3'))) { throw 'Lost data' }
    Write-Output 'SCM lifecycle and data retention passed'
} finally {
    if ($Registered) {
        Stop-Service $Name -ErrorAction SilentlyContinue
        sc.exe delete $Name
    }
}
