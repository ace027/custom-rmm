$ErrorActionPreference = 'Stop'
# Changes nothing. Refuses when a reset could do harm, and tells what it will do.
$live = Join-Path $env:SystemRoot 'SoftwareDistribution'
$old = "$live.rmm-old"
if ((Get-CimInstance Win32_Service -Filter "Name = 'wuauserv'").StartMode -eq 'Disabled') {
    Write-Output 'Refused: the Windows Update service is disabled on this device.'
    exit 1
}
if ((New-Object -ComObject Microsoft.Update.Installer).IsBusy) {
    Write-Output 'Refused: an update is being installed right now.'
    exit 1
}
if ((New-Object -ComObject Microsoft.Update.SystemInfo).RebootRequired) {
    Write-Output 'Refused: a restart is needed to finish an update. Restart the device first.'
    exit 1
}

function Size($folder) {
    $sum = (Get-ChildItem -LiteralPath $folder -Recurse -File -Force -ErrorAction SilentlyContinue |
        Measure-Object Length -Sum).Sum
    "$([int]($sum / 1MB)) MB"
}
Write-Output 'A reset does this:'
Write-Output '- stops the services BITS and wuauserv (Windows Update)'
if (Test-Path -LiteralPath $old) {
    Write-Output "- deletes $old, kept from an earlier reset ($(Size $old))"
}
if (Test-Path -LiteralPath $live) {
    Write-Output "- renames $live to $old ($(Size $live))"
}
Write-Output '- starts Windows Update, which makes a new, empty folder'
Write-Output 'Downloaded updates are fetched again, and the update history in Settings becomes empty.'
Write-Output 'Installed updates stay installed.'
