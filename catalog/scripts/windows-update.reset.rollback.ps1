$ErrorActionPreference = 'Stop'
# Puts the old folder back if it was renamed, and starts what ran before, also
# when the folder cannot be put back.
$live = Join-Path $env:SystemRoot 'SoftwareDistribution'
$old = "$live.rmm-old"
$failed = $false
# The earlier copy was deleted before this mark was made, so a copy that exists
# now is the folder that this run renamed.
if ((Test-Path (Join-Path $env:RMM_WORK_DIR 'moving')) -and (Test-Path -LiteralPath $old)) {
    for ($try = 1; $true; $try++) {
        try {
            # Not Stop-Service's own wait, which has no limit: running out of
            # time here would leave the services stopped.
            foreach ($name in 'BITS', 'wuauserv') {
                Stop-Service $name -NoWait
                (Get-Service $name).WaitForStatus('Stopped', [TimeSpan]::FromSeconds(15))
            }
            if (Test-Path -LiteralPath $live) { Remove-Item -LiteralPath $live -Recurse -Force }
            Rename-Item -LiteralPath $old -NewName (Split-Path $live -Leaf)
            Write-Output "Put $live back."
            break
        } catch {
            # Windows can start the service again at any moment, which locks the folder.
            if ($try -ge 5) {
                Write-Output "Could not put $live back, the old folder is still ${old}: $_"
                $failed = $true
                break
            }
            Start-Sleep -Seconds 3
        }
    }
}
$list = Join-Path $env:RMM_WORK_DIR 'running'
if (Test-Path $list) {
    foreach ($name in [IO.File]::ReadAllLines($list)) {
        for ($try = 1; $true; $try++) {
            try {
                Start-Service $name
                Write-Output "$name is running."
                break
            } catch {
                if ($try -ge 5) {
                    Write-Output "Could not start ${name}: $_"
                    $failed = $true
                    break
                }
                Start-Sleep -Seconds 3
            }
        }
    }
}
if ($failed) { exit 1 }
