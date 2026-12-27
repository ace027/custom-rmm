$ErrorActionPreference = 'Stop'
# Lists the chosen app's processes and, unless mode is 'show only', ends them.
# Ending an app loses its unsaved work. It never touches processes of services
# (session 0), and it stops if several people have the app open and no session
# was given.
$app = $env:RMM_PARAM_APP
$found = @(Get-Process -Name $app -ErrorAction SilentlyContinue)
if ($env:RMM_PARAM_SESSION_ID) {
    $found = @($found | Where-Object { $_.SessionId -eq [int]$env:RMM_PARAM_SESSION_ID })
} else {
    $found = @($found | Where-Object { $_.SessionId -ne 0 })
}
if ($env:RMM_PARAM_PROCESS_ID) {
    $found = @($found | Where-Object { $_.Id -eq [int]$env:RMM_PARAM_PROCESS_ID })
}
if ($found.Count -eq 0) {
    Write-Output "No matching $app process is running. Nothing was changed."
    exit 0
}

$sessions = @($found | ForEach-Object { $_.SessionId } | Sort-Object -Unique)
Write-Output "$app has $($found.Count) process(es) in session $($sessions -join ', '):"
$found | Sort-Object Id | Select-Object -First 20 | ForEach-Object {
    $mb = [int]($_.WorkingSet64 / 1MB)
    Write-Output "  process $($_.Id), session $($_.SessionId), $mb MB, started $($_.StartTime)"
}
if ($env:RMM_PARAM_MODE -ne 'close') {
    Write-Output 'Nothing was closed.'
    exit 0
}
if ($sessions.Count -gt 1) {
    Write-Output 'More than one person has it open. Run it again with a session_id. Nothing was closed.'
    exit 1
}

foreach ($p in $found) {
    # Ending one process often ends the others; one that is gone is fine.
    try { $p.Kill() } catch { if (-not $p.HasExited) { throw } }
}
$late = @($found | Where-Object { -not $_.WaitForExit(15000) })
if ($late.Count -gt 0) {
    Write-Output "Still running after 15 seconds: $(($late | ForEach-Object { $_.Id }) -join ', ')"
    exit 1
}
Write-Output "Closed $($found.Count) process(es)."
