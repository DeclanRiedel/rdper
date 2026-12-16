$ErrorActionPreference = 'Stop'
$Destination = Join-Path $env:LOCALAPPDATA 'Programs\rdper'
New-Item -ItemType Directory -Force $Destination | Out-Null
Copy-Item (Join-Path $PSScriptRoot 'rdper.exe') $Destination -Force
foreach ($Name in @('LICENSE', 'README.md', 'SECURITY.md', 'licenses')) {
    Copy-Item (Join-Path $PSScriptRoot $Name) $Destination -Recurse -Force
}
$Shell = New-Object -ComObject WScript.Shell
$Shortcut = $Shell.CreateShortcut((Join-Path ([Environment]::GetFolderPath('Programs')) 'rdper.lnk'))
$Shortcut.TargetPath = Join-Path $Destination 'rdper.exe'
$Shortcut.WorkingDirectory = $Destination
$Shortcut.Save()
Write-Output "Installed rdper in $Destination"
