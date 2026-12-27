$ErrorActionPreference = 'Stop'
# Puts the old folder back if it was renamed, and starts what ran before.
$live = Join-Path $env:SystemRoot 'SoftwareDistribution'
$old = "$live.rmm-old"
# The earlier copy was deleted before this mark was made, so a copy that exists
# now is the folder that this run renamed.
if ((Test-Path (Join-Path $env:RMM_WORK_DIR 'moving')) -and (Test-Path -LiteralPath $old)) {
    Stop-Service BITS, wuauserv
    if (Test-Path -LiteralPath $live) { Remove-Item -LiteralPath $live -Recurse -Force }
    Rename-Item -LiteralPath $old -NewName (Split-Path $live -Leaf)
    Write-Output "Put $live back."
}
$list = Join-Path $env:RMM_WORK_DIR 'running'
if (Test-Path $list) {
    foreach ($name in [IO.File]::ReadAllLines($list)) {
        Start-Service $name
        Write-Output "$name is running."
    }
}
