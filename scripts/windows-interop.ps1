# Run only on a disposable, elevated Windows CI/lab VM.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'This fixture requires a disposable GitHub-hosted Windows runner.'
}
$User = 'rdper_lab'
$Password = [Guid]::NewGuid().ToString('N') + 'aA1!'
Write-Output "::add-mask::$Password"
$Config = Join-Path $env:RUNNER_TEMP 'rdper-lab.json'
$Terminal = 'HKLM:\SYSTEM\CurrentControlSet\Control\Terminal Server'
$Rdp = Join-Path $Terminal 'WinStations\RDP-Tcp'
$OldDeny = (Get-ItemProperty $Terminal).fDenyTSConnections
$OldNla = (Get-ItemProperty $Rdp).UserAuthentication
$Settings = $null
try {
    $Interfaces = @(Get-NetIPInterface | Where-Object { $_.InterfaceIndex -ne 1 } | Select-Object -ExpandProperty InterfaceAlias -Unique)
    if ($Interfaces.Count -eq 0) { throw 'No external network interfaces were found.' }
    New-NetFirewallRule -Name 'rdper-lab-private' -DisplayName 'rdper disposable lab' -Direction Inbound -Action Block -Protocol TCP -LocalPort 3389 -InterfaceAlias $Interfaces -RemoteAddress Any | Out-Null
    New-LocalUser -Name $User -Password (ConvertTo-SecureString $Password -AsPlainText -Force) | Out-Null
    Add-LocalGroupMember -SID 'S-1-5-32-555' -Member $User
    Set-ItemProperty $Terminal -Name fDenyTSConnections -Value 0
    Set-ItemProperty $Rdp -Name UserAuthentication -Value 1
    $Settings = Get-CimInstance -Namespace 'root/cimv2/terminalservices' -ClassName Win32_TerminalServiceSetting
    $Enabled = Invoke-CimMethod -InputObject $Settings -MethodName SetAllowTSConnections -Arguments @{AllowTSConnections=[uint32]1;ModifyFirewallException=[uint32]0}
    if ($Enabled.ReturnValue -ne 0) { throw 'Could not enable the private RDP listener.' }
    Start-Service TermService
    $Certificate = $null
    for ($Attempt = 0; $Attempt -lt 30; $Attempt++) {
        $Certificate = Get-ChildItem 'Cert:\LocalMachine\Remote Desktop' -ErrorAction SilentlyContinue | Sort-Object NotAfter -Descending | Select-Object -First 1
        if ($Certificate) { break }
        Start-Sleep -Seconds 1
    }
    if (-not $Certificate) { throw 'Windows RDP certificate was not created.' }
    $Hash = [Security.Cryptography.SHA256]::Create().ComputeHash($Certificate.RawData)
    $Fingerprint = ($Hash | ForEach-Object { $_.ToString('X2') }) -join ':'
    @{address='127.0.0.1:3389';username=$User;password=$Password;domain=$env:COMPUTERNAME;security='Nla';fingerprint=$Fingerprint} | ConvertTo-Json | Set-Content -Encoding utf8NoBOM $Config
    $env:RDPER_INTEROP_CONFIG = $Config
    cargo test --locked session::interop::real_server_interoperability -- --ignored --exact
    if ($LASTEXITCODE -ne 0) { throw 'Windows RDP interoperability probe failed.' }
} finally {
    Remove-Item Env:\RDPER_INTEROP_CONFIG -ErrorAction SilentlyContinue
    Remove-Item $Config -Force -ErrorAction SilentlyContinue
    Remove-LocalUser $User -ErrorAction SilentlyContinue
    Set-ItemProperty $Terminal -Name fDenyTSConnections -Value $OldDeny
    Set-ItemProperty $Rdp -Name UserAuthentication -Value $OldNla
    if ($Settings) {
        $Allowed = if ($OldDeny -eq 0) { [uint32]1 } else { [uint32]0 }
        Invoke-CimMethod -InputObject $Settings -MethodName SetAllowTSConnections -Arguments @{AllowTSConnections=$Allowed;ModifyFirewallException=[uint32]0} -ErrorAction SilentlyContinue | Out-Null
    }
    Remove-NetFirewallRule -Name 'rdper-lab-private' -ErrorAction SilentlyContinue
}
