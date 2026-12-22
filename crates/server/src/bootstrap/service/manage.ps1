$ErrorActionPreference = 'Stop'
# The caller may be PowerShell 7. Load only this Windows PowerShell host's modules.
$env:PSModulePath = "$PSHOME\Modules"
$Name = 'YiwoCode'
$Label = 'YiwoCode server (managed)'
$Prefix = '"' + $env:YC_EXE + '" --windows-service '
$Limit = [TimeSpan]::FromSeconds(60)
function Read-Registration {
    $Item = Get-CimInstance Win32_Service -Filter "Name='YiwoCode'"
    if ($Item -and ($Item.DisplayName -cne $Label -or !$Item.PathName.StartsWith($Prefix, [StringComparison]::OrdinalIgnoreCase))) {
        throw 'Refusing another service registration'
    }
    if ($Item) {
        $Arguments = $Item.PathName.Substring($Prefix.Length)
        $Pattern = '\A"--data-dir" "([^"%\r\n]+)"(?: "--config" "[^"%\r\n]+")?(?: "--listen" "[0-9a-f:.\[\]]+")?\z'
        if ($Arguments -cnotmatch $Pattern) { throw 'Unexpected service arguments' }
        $DataPath = $Matches[1]
        if ($env:YC_OPERATION -in 'probe','resume' -and $DataPath -cne $env:YC_DATA) {
            throw 'Different service data directory'
        }
        if (![IO.Path]::IsPathRooted($DataPath)) { throw 'Expected an absolute data directory' }
        $Owner = (Get-Acl -LiteralPath $DataPath).GetOwner([Security.Principal.SecurityIdentifier])
        $Account = $Item.StartName -replace '^\.\\', "$env:COMPUTERNAME\"
        $Sid = if ($Account -eq 'NT AUTHORITY\LocalService') {
            [Security.Principal.SecurityIdentifier]::new([Security.Principal.WellKnownSidType]::LocalServiceSid, $null)
        } else {
            [Security.Principal.NTAccount]::new($Account).Translate([Security.Principal.SecurityIdentifier])
        }
        if (!$Owner.Equals($Sid)) {
            throw 'Service account must own the data directory'
        }
    }
    return $Item
}
function Wait-State([string]$State) {
    (Get-Service -Name $Name).WaitForStatus($State, $Limit)
}
$Existing = Read-Registration
if ($env:YC_OPERATION -eq 'probe') {
    if (!$Existing) { exit 3 }
    exit 0
}
if ($env:YC_OPERATION -in 'install','register') {
    if ($Existing -and $env:YC_OPERATION -eq 'register') { throw 'Service already exists' }
    if ($Existing) {
        if ($Existing.PathName -cne $env:YC_LINE) { throw 'Stop and uninstall before changing parameters' }
        Set-Service -Name $Name -StartupType Automatic
    } else {
        $Owner = (Get-Acl -LiteralPath $env:YC_DATA).GetOwner([Security.Principal.SecurityIdentifier])
        $Account = $Owner.Translate([Security.Principal.NTAccount]).Value
        $Credential = Get-Credential -UserName $Account -Message 'Run YiwoCode as the data owner with Log on as a service rights'
        if (!$Credential -or $Credential.UserName -ne $Account) { throw 'Expected the data owner' }
        New-Service -Name $Name -DisplayName $Label -BinaryPathName $env:YC_LINE -StartupType Automatic -Credential $Credential | Out-Null
    }
    if ($env:YC_NOW -eq '1') { Start-Service $Name; Wait-State Running }
} elseif (!$Existing) {
    if ($env:YC_OPERATION -eq 'status') { Write-Output 'not installed'; exit 0 }
    throw 'Service is not installed'
} else {
    switch ($env:YC_OPERATION) {
        'resume' { Start-Service $Name; Wait-State Running }
        'start' { Start-Service $Name; Wait-State Running }
        'stop' { Stop-Service $Name; Wait-State Stopped }
        'restart' { Restart-Service $Name; Wait-State Running }
        'enable' { Set-Service $Name -StartupType Automatic }
        'disable' { Set-Service $Name -StartupType Disabled }
        'uninstall' {
            if ($Existing.State -ne 'Stopped') { throw 'Stop the service before uninstalling' }
            if ((Invoke-CimMethod -InputObject $Existing -MethodName Delete).ReturnValue -ne 0) { throw 'Service deletion failed' }
            Write-Output 'Service registration removed'
            exit 0
        }
        'status' {}
        default { throw 'Invalid operation' }
    }
}
Read-Registration | Select-Object Name, State, StartMode, StartName
