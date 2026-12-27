<#
.SYNOPSIS
  Checks the agent installer on a throwaway Windows 10 or 11 VM.

.DESCRIPTION
  release-guide.ps1 makes a folder with this file, the installer and check.json
  (the server and an enrollment token). Copy the folder into the VM and
  double-click CHECK.cmd. It runs msi-check.ps1, then installs for real against
  the server, upgrades, and uninstalls. The last line says whether all passed.
#>
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$here = $PSScriptRoot
$msi = Join-Path $here 'rmm-agent.msi'
$upgrade = Join-Path $here 'upgrade-test.msi'
$settings = Join-Path $here 'check.json'
$root = Join-Path $env:ProgramData 'RMM'
$identity = Join-Path $root 'identity.json'

function Check([string]$Name, [bool]$Condition) {
    if (-not $Condition) { throw "FAIL: $Name" }
    Write-Host "PASS: $Name"
}

function Invoke-Msi([string]$Arguments) {
    # No log file: it is not needed here, and the command holds a token.
    $p = Start-Process -FilePath 'msiexec.exe' -ArgumentList "$Arguments /qn" -PassThru
    $null = $p.Handle # keeps the exit code readable after the process ends
    if (-not $p.WaitForExit(300000)) { $p.Kill(); throw 'msiexec did not finish' }
    $p.ExitCode -in 0, 3010
}

function Test-Installed {
    $deadline = (Get-Date).AddSeconds(60)
    while (-not (Get-Service RMMWatchdog -ErrorAction SilentlyContinue | Where-Object { $_.Status -eq 'Running' })) {
        if ((Get-Date) -gt $deadline) { return $false }
        Start-Sleep -Seconds 1
    }
    $true
}

function Get-AgentId { ([IO.File]::ReadAllText($identity) | ConvertFrom-Json).agent_id }

try {
    Write-Host "$((Get-CimInstance Win32_OperatingSystem).Caption), build $([Environment]::OSVersion.Version.Build)"
    $config = [IO.File]::ReadAllText($settings) | ConvertFrom-Json

    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $here 'msi-check.ps1') `
        -Msi $msi -UpgradeMsi $upgrade -LogDir (Join-Path $env:TEMP 'rmm-msi-logs') |
        ForEach-Object { if ($_ -ne 'ALL CHECKS PASSED') { Write-Host $_ } }
    Check 'the installer check' ($LASTEXITCODE -eq 0)

    Check 'real server: install and enroll' (Invoke-Msi "/i `"$msi`" SERVER_URL=$($config.server) ENROLL_TOKEN=$($config.token)")
    Check 'real server: service runs' (Test-Installed)
    $id = Get-AgentId
    Write-Host '  Waiting two minutes, so that the device reports to the server.'
    Start-Sleep -Seconds 120
    Check 'upgrade' (Invoke-Msi "/i `"$upgrade`"")
    Check 'upgrade: service runs' (Test-Installed)
    Check 'upgrade: still the same device' ((Get-AgentId) -eq $id)
    Check 'nothing was set aside as untrusted' (@(Get-ChildItem $env:ProgramData -Filter 'RMM-untrusted-*' -Force).Count -eq 0)
    Start-Sleep -Seconds 60
    Check 'uninstall' (Invoke-Msi "/x `"$upgrade`"")
    Check 'uninstall: nothing left' (-not (Test-Path -LiteralPath $root) -and -not (Get-Service RMMWatchdog -ErrorAction SilentlyContinue))
    # The token stays on a failure, so that the check can run again after going back to the snapshot.
    Remove-Item -LiteralPath $settings -Force
    Write-Host 'ALL CHECKS PASSED' -ForegroundColor Green
}
catch {
    Write-Host "$_" -ForegroundColor Red
    Write-Host 'NOT PASSED. Copy this text, and put the VM back to its snapshot before you try again.' -ForegroundColor Red
    exit 1
}
