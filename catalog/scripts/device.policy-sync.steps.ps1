$ErrorActionPreference = 'Stop'
# Asks Windows to fetch its policies now: the Intune sync, if the device is
# enrolled, and then Group Policy for the computer. No /force, /boot or /logoff,
# so it never restarts the device or signs anyone out.
$path = '\Microsoft\Windows\EnterpriseMgmt\*'
$tasks = @(Get-ScheduledTask -TaskPath $path -ErrorAction SilentlyContinue)
$sync = @($tasks | Where-Object { $_.TaskName -eq 'PushLaunch' })
if ($sync.Count -eq 0) {
    $sync = @($tasks | Where-Object { $_.TaskName -eq 'Schedule #3 created by enrollment client' })
}
if ($sync.Count -gt 0) {
    $sync | Start-ScheduledTask
    Write-Output 'Intune: sync started. It continues in the background.'
} else {
    Write-Output 'Intune: this device has no enrollment sync task, so nothing was started.'
}

if (-not (Get-CimInstance Win32_ComputerSystem).PartOfDomain) {
    Write-Output 'Group Policy: not joined to a domain, so only local policy is refreshed.'
}
gpupdate.exe /target:computer /wait:240
if ($LASTEXITCODE -ne 0) {
    Write-Output "Group Policy could not be refreshed (code $LASTEXITCODE)."
    exit 1
}
