$ErrorActionPreference = 'Stop'
# Renames SoftwareDistribution, which only administrators can change, so that
# Windows Update starts with an empty one. The old folder is kept.
if ($env:RMM_PARAM_MODE -ne 'reset') {
    Write-Output 'Nothing was changed.'
    exit 0
}
$live = Join-Path $env:SystemRoot 'SoftwareDistribution'
$old = "$live.rmm-old"

# For the rollback: which services ran, and whether the folder may have moved.
$running = @(Get-Service BITS, wuauserv | Where-Object { $_.Status -ne 'Stopped' } |
    ForEach-Object { $_.Name })
[IO.File]::WriteAllLines((Join-Path $env:RMM_WORK_DIR 'running'), [string[]]$running)
if (Test-Path -LiteralPath $old) { Remove-Item -LiteralPath $old -Recurse -Force }
[IO.File]::WriteAllText((Join-Path $env:RMM_WORK_DIR 'moving'), '')

for ($try = 1; $true; $try++) {
    Stop-Service BITS, wuauserv
    if (-not (Test-Path -LiteralPath $live)) { break }
    try {
        Rename-Item -LiteralPath $live -NewName (Split-Path $old -Leaf)
        Write-Output "Renamed $live to $old."
        break
    } catch {
        # Windows can start the service again at any moment, which locks the folder.
        if ($try -ge 5) { throw }
        Start-Sleep -Seconds 3
    }
}

Start-Service wuauserv
if ($running -contains 'BITS') { Start-Service BITS }
for ($i = 0; $i -lt 60 -and -not (Test-Path -LiteralPath $live); $i++) { Start-Sleep -Seconds 1 }
if (-not (Test-Path -LiteralPath $live)) {
    Write-Output 'Windows Update did not make a new folder.'
    exit 1
}
Write-Output 'Windows Update is running with a new folder. Check for updates again.'
