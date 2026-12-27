<#
.SYNOPSIS
  Checks MSI install rollback, install, repair, upgrade and uninstall on a Windows
  machine, and that a standard user cannot get at the agent's data folder.

.DESCRIPTION
  Run as administrator on a disposable machine (CI runner or throwaway VM). It
  exits non-zero on the first failed check and prints one PASS or FAIL line per
  check. Verbose msiexec logs are written to -LogDir. It creates a temporary
  standard user and removes it again.

  Exit codes 0 and 3010 (reboot required) from msiexec count as success.
#>
param(
    [Parameter(Mandatory = $true)][string]$Msi,
    # The same installer built with a higher version, for the upgrade checks.
    [Parameter(Mandatory = $true)][string]$UpgradeMsi,
    [string]$LogDir = (Join-Path (Get-Location) 'msi-logs')
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$ServiceName = 'RMMWatchdog'
$TestToken = 'rmmenr_test'

# Lines of a log that contain the token, with the token masked, for diagnosis.
function Get-TokenLeak([string]$Path) {
    Select-String -LiteralPath $Path -Pattern $TestToken -SimpleMatch |
        ForEach-Object { "  line $($_.LineNumber): " + $_.Line.Replace($TestToken, '<TOKEN>') }
}

# Which installer action failed, with the token masked, for diagnosis.
function Get-MsiFailure([string]$Path) {
    Select-String -LiteralPath $Path -Pattern 'RmmEnroll|Return value 3|returned actual error code' |
        Select-Object -First 15 |
        ForEach-Object { "  line $($_.LineNumber): " + $_.Line.Replace($TestToken, '<TOKEN>') }
}

# State of the stub server job, including the error that ended it, for diagnosis.
function Get-StubState($Job, [string]$BodyFile) {
    "  stub job state: $($Job.State); request received: $(Test-Path -LiteralPath $BodyFile)"
    $child = $Job.ChildJobs[0]
    if ($child.JobStateInfo.Reason) { "  stub job error: $($child.JobStateInfo.Reason.Message)" }
    foreach ($e in $child.Error) { "  stub job error: $e" }
}

$ProgFiles = Join-Path $env:ProgramFiles 'RMM'
$DataRoot = Join-Path $env:ProgramData 'RMM'
$Bootstrap = Join-Path $DataRoot 'bootstrap'
$BootstrapExe = Join-Path $Bootstrap 'rmm-agent.exe'
$RunKey = 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Run'

function Pass([string]$Name) { Write-Host "PASS: $Name" }

function Fail([string]$Name, [string]$Detail) {
    Write-Host "FAIL: $Name - $Detail"
    throw "check failed: $Name"
}

function Check([string]$Name, [bool]$Condition, [string]$Detail) {
    if ($Condition) { Pass $Name } else { Fail $Name $Detail }
}

function Get-Svc { Get-CimInstance -ClassName Win32_Service -Filter "Name='$ServiceName'" -ErrorAction SilentlyContinue }

function Invoke-Msi([string]$Verb, [string]$Log, [string]$Extra, [string]$Package = $Msi, [string]$Ui = '/qn') {
    $argLine = "$Verb `"$Package`" $Ui /l*v `"$Log`" $Extra"
    $p = Start-Process -FilePath 'msiexec.exe' -ArgumentList $argLine -PassThru -NoNewWindow
    $null = $p.Handle # keeps the exit code readable after the process ends
    if (-not $p.WaitForExit(300000)) { $p.Kill(); throw "msiexec did not finish, see $Log" }
    return [int]$p.ExitCode
}

function Test-MsiOk([int]$Code) { return ($Code -eq 0 -or $Code -eq 3010) }

function Wait-ServiceRunning([int]$Seconds) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    do {
        $s = Get-Svc
        if ($s -and $s.State -eq 'Running') { return $true }
        Start-Sleep -Seconds 1
    } while ((Get-Date) -lt $deadline)
    return $false
}

function Get-Hash([string]$Path) { (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash }

function Test-RunValue {
    $item = Get-ItemProperty -Path $RunKey -Name 'RMMSession' -ErrorAction SilentlyContinue
    return [bool]$item
}

# A throwaway standard user, standing in for anyone who can sign in to the PC.
$UserName = 'rmmcheck'
$script:UserCred = $null
$UserScript = Join-Path $env:PUBLIC 'rmm-check.ps1'

function New-TestUser {
    $plain = 'Aa1!' + [guid]::NewGuid().ToString('N')
    $secure = ConvertTo-SecureString $plain -AsPlainText -Force
    New-LocalUser -Name $UserName -Password $secure -AccountNeverExpires | Out-Null
    Add-LocalGroupMember -SID 'S-1-5-32-545' -Member $UserName -ErrorAction SilentlyContinue
    $script:UserCred = New-Object Management.Automation.PSCredential("$env:COMPUTERNAME\$UserName", $secure)
}

# Runs a script as the standard user: 0 when it succeeded, 7 when it was refused.
function Invoke-AsUser([string]$Body) {
    $text = "`$ErrorActionPreference = 'Stop'; try { $Body; exit 0 } catch { exit 7 }"
    # From a file: a command line for another user is limited to 1024 characters.
    [System.IO.File]::WriteAllText($UserScript, $text)
    $p = Start-Process -FilePath 'powershell.exe' -Credential $script:UserCred -PassThru `
        -WorkingDirectory $env:SystemRoot `
        -ArgumentList '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', $UserScript
    $null = $p.Handle # keeps the exit code readable after the process ends
    if (-not $p.WaitForExit(60000)) { $p.Kill(); throw 'the command run as the standard user hung' }
    return [int]$p.ExitCode
}

function Get-OwnerSid([string]$Path) {
    (Get-Acl -LiteralPath $Path).GetOwner([Security.Principal.SecurityIdentifier]).Value
}

# The folder belongs to SYSTEM or Administrators, only they have access, and a
# standard user who tries to change that is refused.
function Test-Locked([string]$When) {
    $owner = Get-OwnerSid $DataRoot
    $rules = (Get-Acl -LiteralPath $DataRoot).GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier])
    $others = @($rules | Where-Object { $_.IdentityReference.Value -notin 'S-1-5-18', 'S-1-5-32-544' })
    $code = Invoke-AsUser @"
icacls.exe '$DataRoot' /grant '${UserName}:(OI)(CI)F' | Out-Null
Set-Content -LiteralPath '$DataRoot\by-user.txt' -Value 'x'
"@
    $wrote = Test-Path -LiteralPath (Join-Path $DataRoot 'by-user.txt')
    Check "${When}: folder access" ($code -eq 7 -and -not $wrote) 'unexpected result'
    Check "${When}: folder owner" ($owner -in 'S-1-5-18', 'S-1-5-32-544') 'unexpected owner'
    Check "${When}: folder access list" ($others.Count -eq 0) 'unexpected entries'
}

if (-not (Test-Path -LiteralPath $Msi)) { throw "MSI not found: $Msi" }
$Msi = (Resolve-Path -LiteralPath $Msi).Path
if (-not (Test-Path -LiteralPath $UpgradeMsi)) { throw "MSI not found: $UpgradeMsi" }
$UpgradeMsi = (Resolve-Path -LiteralPath $UpgradeMsi).Path
$principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'run as administrator'
}
New-Item -ItemType Directory -Force -Path $LogDir | Out-Null
$LogDir = (Resolve-Path -LiteralPath $LogDir).Path

# Fail fast on a dirty machine: results would be meaningless.
if (Get-Svc) { Fail 'clean machine' "service $ServiceName already exists" }
if (Test-Path -LiteralPath $ProgFiles) { Fail 'clean machine' "$ProgFiles already exists" }
if (Test-Path -LiteralPath $DataRoot) { Fail 'clean machine' "$DataRoot already exists" }
Pass 'clean machine (no RMMWatchdog, Program Files\RMM or ProgramData\RMM)'

$installed = $false
$elsewhere = Join-Path $env:PUBLIC 'rmm-check'
try {
    # 1. Enrollment against an unreachable server must fail and roll back cleanly.
    $log1 = Join-Path $LogDir 'install-rollback.log'
    $code = Invoke-Msi '/i' $log1 "SERVER_URL=https://127.0.0.1:9 ENROLL_TOKEN=$TestToken"
    Check 'enroll failure fails the install' (-not (Test-MsiOk $code)) "msiexec exit $code, expected non-zero"
    Pass "msiexec exit code $code"
    Check 'rollback: no RMMWatchdog service' ($null -eq (Get-Svc)) 'service still present'
    Check 'rollback: no Program Files\RMM' (-not (Test-Path -LiteralPath $ProgFiles)) "$ProgFiles still present"
    Check 'rollback: no ProgramData\RMM\bootstrap' (-not (Test-Path -LiteralPath $Bootstrap)) "$Bootstrap still present"
    Check 'rollback: no ProgramData\RMM left behind' (-not (Test-Path -LiteralPath $DataRoot)) "$DataRoot still present after the failed install (agent state outside MSI components?)"
    Check 'rollback: no Run value'(-not (Test-RunValue)) 'RMMSession Run value still present'
    $leak = Select-String -LiteralPath $log1 -Pattern $TestToken -SimpleMatch -Quiet
    if ($leak) { Get-TokenLeak $log1 | Write-Host }
    Check 'log does not contain the token' (-not $leak) "$log1 contains the enrollment token"
    # The failure must come from the enroll action, not from some other step.
    # HideTarget on that action also hides the agent's output, so match the
    # installer's own result line for it instead of the agent's error text.
    $ran = Select-String -LiteralPath $log1 -Pattern 'RmmEnrollRun.*(Return value 3|returned actual error code)' -Quiet
    if (-not $ran) {
        Get-MsiFailure $log1 | Write-Host
    }
    Check 'rollback: the enroll action is what failed' $ran "$log1 shows no failure of RmmEnrollRun"

    # 1b. Successful enrollment against a local stub server (loopback http is accepted).
    $port = 18943
    $stubBody = Join-Path $LogDir 'stub-request.json'
    $stubReady = Join-Path $LogDir 'stub-ready'
    Remove-Item -LiteralPath $stubBody, $stubReady -Force -ErrorAction SilentlyContinue
    $stubTimer = [System.Diagnostics.Stopwatch]::StartNew()
    $stub = Start-Job -ArgumentList $port, $stubBody, $stubReady -ScriptBlock {
        param($Port, $BodyFile, $ReadyFile)
        $ErrorActionPreference = 'Stop'
        # Built before listening, so a slow machine does not delay the reply.
        $resp = @{
            agent_id = '00000000-0000-0000-0000-0000000000a1'
            device_id = '00000000-0000-0000-0000-0000000000d1'
            client_id = '00000000-0000-0000-0000-0000000000c1'
            nats_url = 'nats://127.0.0.1:4222'
            trust = @{ manifest = $null; revocations = $null; techlist = $null }
            status = 'active'
        } | ConvertTo-Json -Depth 4
        $bytes = [System.Text.Encoding]::UTF8.GetBytes($resp)
        $l = New-Object System.Net.HttpListener
        $l.Prefixes.Add("http://127.0.0.1:$Port/")
        $l.Start()
        try {
            [System.IO.File]::WriteAllText($ReadyFile, 'ready')
            $ctx = $l.GetContext()
            $reader = New-Object System.IO.StreamReader($ctx.Request.InputStream)
            [System.IO.File]::WriteAllText($BodyFile, $reader.ReadToEnd())
            $ctx.Response.ContentType = 'application/json'
            $ctx.Response.OutputStream.Write($bytes, 0, $bytes.Length)
            $ctx.Response.Close()
        } finally { $l.Stop() }
    }
    try {
        # The agent gives up connecting after a few seconds, so do not start the
        # install until the stub is listening. Starting the job can be slow.
        while (-not (Test-Path -LiteralPath $stubReady) -and $stub.State -in 'NotStarted', 'Running' -and $stubTimer.Elapsed.TotalSeconds -lt 60) {
            Start-Sleep -Milliseconds 200
        }
        $listening = Test-Path -LiteralPath $stubReady
        if (-not $listening) { Get-StubState $stub $stubBody | Write-Host }
        Check 'stub server is listening' $listening "not listening after $([int]$stubTimer.Elapsed.TotalSeconds) s"
        Write-Host "  stub server ready after $([math]::Round($stubTimer.Elapsed.TotalSeconds, 1)) s"
        $logE = Join-Path $LogDir 'install-enroll.log'
        $code = Invoke-Msi '/i' $logE "SERVER_URL=http://127.0.0.1:$port ENROLL_TOKEN=$TestToken"
        $installed = $true
        if (-not (Test-MsiOk $code)) {
            Get-MsiFailure $logE | Write-Host
            Get-StubState $stub $stubBody | Write-Host
        }
        Check 'enroll install succeeds' (Test-MsiOk $code) "msiexec exit $code"
        Check 'stub server received the enrollment request' (Test-Path -LiteralPath $stubBody) 'no request reached the stub'
        Check 'stub request carried the token' ((Get-Content -LiteralPath $stubBody -Raw) -match [regex]::Escape($TestToken)) 'token missing from request'
        $identityFile = Join-Path $DataRoot 'identity.json'
        Check 'enrolled: identity.json exists' (Test-Path -LiteralPath $identityFile) "$identityFile missing"
        Check 'enrolled: identity has the stub agent id' ((Get-Content -LiteralPath $identityFile -Raw) -match '0000000000a1') 'agent_id not in identity.json'
        $leak = Select-String -LiteralPath $logE -Pattern $TestToken -SimpleMatch -Quiet
        if ($leak) { Get-TokenLeak $logE | Write-Host }
        Check 'enroll success log does not contain the token' (-not $leak) "$logE contains the enrollment token"
        $p = Start-Process -FilePath $BootstrapExe -NoNewWindow -Wait -PassThru -ArgumentList @('enroll', '--server', "http://127.0.0.1:$port", '--token', $TestToken, '--if-not-enrolled')
        Check '--if-not-enrolled exits 0 when enrolled' ($p.ExitCode -eq 0) "exit $($p.ExitCode)"
    }
    finally {
        Stop-Job -Job $stub -ErrorAction SilentlyContinue
        Remove-Job -Job $stub -Force -ErrorAction SilentlyContinue
    }
    $code = Invoke-Msi '/x' (Join-Path $LogDir 'uninstall-enroll.log') ''
    Check 'enroll install: uninstall succeeds' (Test-MsiOk $code) "msiexec exit $code"
    $installed = $false
    Check 'enroll install: ProgramData\RMM gone' (-not (Test-Path -LiteralPath $DataRoot)) "$DataRoot still present"

    # 2. Plain install without a token.
    $log2 = Join-Path $LogDir 'install.log'
    $code = Invoke-Msi '/i' $log2 ''
    $installed = $true
    Check 'install succeeds' (Test-MsiOk $code) "msiexec exit $code"
    $svc = Get-Svc
    Check 'service exists' ($null -ne $svc) "$ServiceName missing"
    Check 'service runs as LocalSystem' ($svc.StartName -eq 'LocalSystem') "StartName is $($svc.StartName)"
    Check 'service start mode is Auto' ($svc.StartMode -eq 'Auto') "StartMode is $($svc.StartMode)"
    Check 'service Running within 30 s' (Wait-ServiceRunning 30) 'service not Running after 30 s'
    Check 'bootstrap agent exists' (Test-Path -LiteralPath $BootstrapExe) "$BootstrapExe missing"
    Check 'HKLM Run value RMMSession exists' (Test-RunValue) 'Run value missing'

    # 3. Repair must not touch updater-owned slots or state. Stop the service first
    # so the watchdog cannot rewrite them while the hashes are being taken.
    Stop-Service -Name $ServiceName -Force
    $slotDir = Join-Path $DataRoot 'slots\a'
    New-Item -ItemType Directory -Force -Path $slotDir | Out-Null
    $slotExe = Join-Path $slotDir 'rmm-agent.exe'
    $stateJson = Join-Path $DataRoot 'state.json'
    Copy-Item -LiteralPath $BootstrapExe -Destination $slotExe
    $fs = [System.IO.File]::Open($slotExe, 'Append')
    try { $fs.WriteByte(0x5A) } finally { $fs.Dispose() }
    [System.IO.File]::WriteAllText($stateJson, '{"active":"a","marker":"msi-check"}')
    $slotBefore = Get-Hash $slotExe
    $stateBefore = Get-Hash $stateJson
    $log3 = Join-Path $LogDir 'repair.log'
    $code = Invoke-Msi '/fa' $log3 ''
    Check 'repair succeeds' (Test-MsiOk $code) "msiexec exit $code"
    Check 'repair keeps slot binary' ((Get-Hash $slotExe) -eq $slotBefore) 'slots\a\rmm-agent.exe hash changed'
    Check 'repair keeps state.json' ((Get-Hash $stateJson) -eq $stateBefore) 'state.json hash changed'
    Check 'service Running after repair' (Wait-ServiceRunning 30) 'service not Running 30 s after repair'

    # 4. Uninstall removes everything.
    $log4 = Join-Path $LogDir 'uninstall.log'
    $code = Invoke-Msi '/x' $log4 ''
    Check 'uninstall succeeds' (Test-MsiOk $code) "msiexec exit $code"
    $installed = $false
    Check 'uninstall: service gone' ($null -eq (Get-Svc)) 'service still present'
    Check 'uninstall: Program Files\RMM gone' (-not (Test-Path -LiteralPath $ProgFiles)) "$ProgFiles still present"
    Check 'uninstall: ProgramData\RMM gone (slots and state included)' (-not (Test-Path -LiteralPath $DataRoot)) "$DataRoot still present"
    Check 'uninstall: Run value gone' (-not (Test-RunValue)) 'RMMSession Run value still present'

    # 5. A folder that a standard user made before the first install is not used.
    New-TestUser
    $exe = Join-Path $env:SystemRoot 'System32\where.exe'
    $planted = '{"active":"a","active_version":"0.0.1","previous":null,"release_seq_floor":0,"bad_hashes":[]}'
    $code = Invoke-AsUser @"
New-Item -ItemType Directory -Path '$DataRoot\slots\a', '$elsewhere' | Out-Null
Copy-Item -LiteralPath '$exe' -Destination '$DataRoot\slots\a\rmm-agent.exe'
Set-Content -LiteralPath '$DataRoot\state.json' -Value '$planted'
New-Item -ItemType Junction -Path '$DataRoot\trust' -Target '$elsewhere' | Out-Null
"@
    Check 'setup: folder exists' ($code -eq 0 -and (Test-Path -LiteralPath $DataRoot)) "exit $code"
    $code = Invoke-Msi '/i' (Join-Path $LogDir 'install-planted.log') ''
    $installed = $true
    Check 'existing folder: install succeeds' (Test-MsiOk $code) "msiexec exit $code"
    Check 'existing folder: service Running' (Wait-ServiceRunning 30) 'service not Running after 30 s'
    Test-Locked 'existing folder'
    foreach ($name in 'slots', 'state.json', 'trust') {
        Check "existing folder: $name is not kept" (-not (Test-Path -LiteralPath (Join-Path $DataRoot $name))) "$name was kept"
    }
    Check 'existing folder: bootstrap agent exists' (Test-Path -LiteralPath $BootstrapExe) "$BootstrapExe missing"

    # 6. An upgrade keeps everything a healthy PC has.
    Stop-Service -Name $ServiceName -Force
    New-Item -ItemType Directory -Force -Path $slotDir | Out-Null
    Copy-Item -LiteralPath $BootstrapExe -Destination $slotExe
    $identityFile = Join-Path $DataRoot 'identity.json'
    $keyFile = Join-Path $DataRoot 'agent.key'
    [System.IO.File]::WriteAllText($stateJson, '{"active":"a","marker":"msi-check"}')
    [System.IO.File]::WriteAllText($identityFile, 'msi-check identity')
    [System.IO.File]::WriteAllText($keyFile, 'msi-check key')
    function Get-InstalledVersion {
        Get-ItemProperty 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*' |
            Where-Object { $_.PSObject.Properties['DisplayName'] -and $_.DisplayName -eq 'RMM Agent' } |
            ForEach-Object { $_.DisplayVersion }
    }
    $oldVersion = Get-InstalledVersion
    $before = $identityFile, $keyFile, $stateJson, $slotExe | ForEach-Object { Get-Hash $_ }
    # 6a. A failed upgrade (enrollment fails) puts the old version back.
    # Running again first, as on a real PC: the installer restarts what it stopped.
    Start-Service -Name $ServiceName
    Check 'failed upgrade: service Running before' (Wait-ServiceRunning 30) 'service not Running after 30 s'
    $code = Invoke-Msi '/i' (Join-Path $LogDir 'upgrade-rollback.log') "SERVER_URL=https://127.0.0.1:9 ENROLL_TOKEN=$TestToken" $UpgradeMsi
    Check 'failed upgrade: fails' (-not (Test-MsiOk $code)) "msiexec exit $code, expected non-zero"
    Check 'failed upgrade: old version is back' ((Get-InstalledVersion) -eq $oldVersion) "found $(Get-InstalledVersion)"
    $back = Wait-ServiceRunning 60
    if (-not $back) {
        Get-Svc | Format-List State, ExitCode, ServiceSpecificExitCode | Out-String | Write-Host
        Select-String -LiteralPath (Join-Path $LogDir 'upgrade-rollback.log') -Pattern 'Error 19|Rollback: .*service|Executing op: Service' |
            ForEach-Object { "  $($_.Line)" } | Write-Host
    }
    Check 'failed upgrade: service Running' $back 'service not Running after 60 s'
    Check 'failed upgrade: bootstrap agent exists' (Test-Path -LiteralPath $BootstrapExe) "$BootstrapExe missing"
    $after = $identityFile, $keyFile, $stateJson, $slotExe | ForEach-Object { Get-Hash $_ }
    Check 'failed upgrade keeps identity, key, state and slot' (($before -join ',') -eq ($after -join ',')) 'a file changed'

    # 6b. Started as by a double-click: the searches run in the window's part of
    # the install and only secure properties reach the elevated part.
    $logU = Join-Path $LogDir 'upgrade.log'
    $code = Invoke-Msi '/i' $logU '' $UpgradeMsi '/qr'
    Check 'upgrade: searches ran in the window part' (Select-String -LiteralPath $logU -Pattern 'Skipping AppSearch action: already done on client side' -SimpleMatch -Quiet) "not in $logU"
    Check 'upgrade: new version installed' ((Get-InstalledVersion) -eq '99.0.0') "found $(Get-InstalledVersion)"
    Check 'upgrade succeeds' (Test-MsiOk $code) "msiexec exit $code"
    Check 'upgrade: service Running' (Wait-ServiceRunning 30) 'service not Running after 30 s'
    Check 'upgrade: bootstrap agent exists' (Test-Path -LiteralPath $BootstrapExe) "$BootstrapExe missing"
    $after = $identityFile, $keyFile, $stateJson, $slotExe | ForEach-Object { Get-Hash $_ }
    Check 'upgrade keeps identity, key, state and slot' (($before -join ',') -eq ($after -join ',')) 'a file changed'
    Test-Locked 'upgrade'

    # 7. A PC whose folder belongs to a standard user, as an older installer could
    # leave it, keeps its identity but not the programs from that folder.
    Stop-Service -Name $ServiceName -Force
    icacls.exe $DataRoot /setowner $UserName | Out-Null
    Check 'setup: folder owner changed' ($LASTEXITCODE -eq 0) "icacls exit $LASTEXITCODE"
    $code = Invoke-Msi '/fa' (Join-Path $LogDir 'repair-owned.log') '' $UpgradeMsi
    Check 'changed owner: repair succeeds' (Test-MsiOk $code) "msiexec exit $code"
    Check 'changed owner: service Running' (Wait-ServiceRunning 30) 'service not Running after 30 s'
    Test-Locked 'changed owner'
    Check 'changed owner: identity and key kept' ((Get-Hash $identityFile) -eq $before[0] -and (Get-Hash $keyFile) -eq $before[1]) 'a file changed'
    Check 'changed owner: old slot is not used' (-not (Test-Path -LiteralPath $slotExe)) "$slotExe was kept"
    Check 'changed owner: bootstrap agent exists' (Test-Path -LiteralPath $BootstrapExe) "$BootstrapExe missing"

    # 8. Every service start takes the folder back.
    Stop-Service -Name $ServiceName -Force
    icacls.exe $DataRoot /setowner $UserName | Out-Null
    Start-Service -Name $ServiceName
    Check 'service start: service Running' (Wait-ServiceRunning 30) 'service not Running after 30 s'
    Test-Locked 'service start'
    Check 'service start: identity kept' ((Get-Hash $identityFile) -eq $before[0]) 'identity.json changed'

    # 9. The next installer run still knows, and rebuilds the folder.
    Stop-Service -Name $ServiceName -Force
    New-Item -ItemType Directory -Force -Path $slotDir | Out-Null
    Copy-Item -LiteralPath $BootstrapExe -Destination $slotExe
    $code = Invoke-Msi '/fa' (Join-Path $LogDir 'repair-after-start.log') '' $UpgradeMsi
    Check 'repair after start: succeeds' (Test-MsiOk $code) "msiexec exit $code"
    Check 'repair after start: service Running' (Wait-ServiceRunning 30) 'service not Running after 30 s'
    Check 'repair after start: identity kept' ((Get-Hash $identityFile) -eq $before[0]) 'identity.json changed'
    Check 'repair after start: old slot is not used' (-not (Test-Path -LiteralPath $slotExe)) "$slotExe was kept"

    $code = Invoke-Msi '/x' (Join-Path $LogDir 'uninstall-upgraded.log') '' $UpgradeMsi
    Check 'uninstall after upgrade succeeds' (Test-MsiOk $code) "msiexec exit $code"
    $installed = $false
    Check 'uninstall after upgrade: ProgramData\RMM gone' (-not (Test-Path -LiteralPath $DataRoot)) "$DataRoot still present"
    Write-Host 'ALL CHECKS PASSED'
}
catch {
    Write-Host "ERROR: $($_.Exception.Message)"
    if ($installed) {
        # Best-effort cleanup so a failed run does not leave the machine dirty.
        foreach ($package in $UpgradeMsi, $Msi) {
            try { Invoke-Msi '/x' (Join-Path $LogDir 'cleanup.log') '' $package | Out-Null } catch { }
        }
    }
    exit 1
}
finally {
    if ($script:UserCred) {
        Remove-LocalUser -Name $UserName -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $elsewhere, $UserScript -Force -ErrorAction SilentlyContinue
    }
}
