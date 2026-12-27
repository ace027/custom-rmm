<#
.SYNOPSIS
  Runs release-guide.ps1 from a new server to a tried-out fix, with throwaway
  keys and a stand-in for the server. For CI; works in Windows PowerShell 5.1 and pwsh.

.DESCRIPTION
  Answers the guide's questions itself. Not covered: YubiKeys, signing in with
  Azure, installing programs, building the MSI, and the installer in a VM.
#>
param([int]$Port = 18944)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent $PSScriptRoot
$onWindows = $env:OS -eq 'Windows_NT'
$exe = if ($onWindows) { '.exe' } else { '' }
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repo 'target' }
$sign = Join-Path $target "release/rmm-sign$exe"
$work = Join-Path ([IO.Path]::GetTempPath()) "guide-$([guid]::NewGuid().ToString('N').Substring(0, 8))"
$dirs = @{}
foreach ($d in 'work', 'stick', 'root', 'copy', 'build', 'server', 'keys') {
    $dirs[$d] = Join-Path $work $d
    $null = New-Item -ItemType Directory -Path $dirs[$d]
}

function Assert([string]$Name, [bool]$Ok) {
    if (-not $Ok) { throw "FAIL: $Name" }
    Write-Host "PASS: $Name" -ForegroundColor Green
}

# Every script must at least parse here.
foreach ($f in Get-ChildItem -LiteralPath $PSScriptRoot -Filter '*.ps1') {
    $errors = $null
    $null = [Management.Automation.Language.Parser]::ParseFile($f.FullName, [ref]$null, [ref]$errors)
    Assert "$($f.Name) parses" (@($errors).Count -eq 0)
}

function Invoke-Cargo([string[]]$Arguments) {
    $old = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    Push-Location $repo
    try { & cargo @Arguments 2>&1 | ForEach-Object { "$_" } | Write-Host } finally { Pop-Location; $ErrorActionPreference = $old }
    if ($LASTEXITCODE -ne 0) { throw "cargo $($Arguments -join ' ') failed" }
}
Invoke-Cargo 'build', '--quiet', '--release', '--locked', '-p', 'rmm-sign'

$env:RMM_SIGN_PASSPHRASE = 'throwaway key for a test'
$env:RMM_ADMIN_TOKEN = 'test-token'
foreach ($k in 'catalog', 'release') { & $sign keygen-root --out (Join-Path $dirs.keys "$k.age") | Out-Null }
$command = & $sign keygen-command --out (Join-Path $dirs.keys 'command.seed')
$commandKey = (($command | Where-Object { $_ -like 'public=*' }) -split '=')[1]
$commandId = (($command | Where-Object { $_ -like 'key_id=*' }) -split '=')[1]

# The stand-in keeps what it gets as files and logs each request.
$server = Start-Job -ArgumentList $Port, $dirs.server, $sign, (Join-Path $repo 'catalog') -ScriptBlock {
    param($Port, $Dir, $Sign, $Catalog)
    $ErrorActionPreference = 'Stop'
    $catalogItems = New-Object Collections.ArrayList
    $hooks = New-Object Collections.ArrayList
    $release = $null
    $blocks = Get-ChildItem $Catalog -Filter '*.json' | ForEach-Object {
        $d = [IO.File]::ReadAllText($_.FullName) | ConvertFrom-Json
        foreach ($stage in 'precheck', 'steps', 'verify', 'rollback', 'snapshot') { $d.$stage | Where-Object { $_ -and $_.block -ne 'patch.install' } | ForEach-Object { $_.block } }
    } | Sort-Object -Unique
    $now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    $listener = New-Object Net.HttpListener
    $listener.Prefixes.Add("http://localhost:$Port/")
    $listener.Start()
    while ($true) {
        $c = $listener.GetContext()
        $path = $c.Request.Url.AbsolutePath
        $method = $c.Request.HttpMethod
        $memory = New-Object IO.MemoryStream
        $c.Request.InputStream.CopyTo($memory)
        $body = $memory.ToArray()
        [IO.File]::AppendAllText("$Dir/log.txt", "$method $path`n")
        $status = 200
        $reply = $null
        $bytes = $null
        $kind = $path.Split('/')[-1]
        if ($path -eq '/stop') { $c.Response.Close(); break }
        if ($path -eq '/healthz') { $reply = @{} }
        elseif ($c.Request.Headers['Authorization'] -ne 'Bearer test-token') { $status = 401 }
        elseif ($path -like '/api/v1/trust/*') {
            $file = "$Dir/$kind.env"
            if ($method -eq 'PUT') {
                [IO.File]::WriteAllBytes($file, $body)
                $status = 204
                if ($kind -eq 'release') {
                    $lines = @(& $Sign inspect $file)
                    $release = $lines[[array]::IndexOf($lines, '{')..($lines.Count - 1)] -join "`n" | ConvertFrom-Json
                }
            }
            elseif (Test-Path $file) { $bytes = [IO.File]::ReadAllBytes($file) }
            else { $status = 404 }
        }
        elseif ($path -eq '/api/v1/catalog/blocks') { $reply = @{ blocks = @($blocks | ForEach-Object { @{ name = $_ } }) } }
        elseif ($path -eq '/api/v1/catalog' -and $method -eq 'PUT') {
            [IO.File]::WriteAllBytes("$Dir/definition.env", $body)
            $lines = @(& $Sign inspect "$Dir/definition.env")
            $d = $lines[[array]::IndexOf($lines, '{')..($lines.Count - 1)] -join "`n" | ConvertFrom-Json
            $null = $catalogItems.Add(@{ id = $d.id; version = $d.version; title = $d.title; content_id = "id of $($d.id)" })
            $status = 201
            $reply = @{}
        }
        elseif ($path -eq '/api/v1/catalog') { $reply = @($catalogItems) }
        elseif ($path -eq '/api/v1/webhooks' -and $method -eq 'POST') {
            $h = [Text.Encoding]::UTF8.GetString($body) | ConvertFrom-Json
            $null = $hooks.Add(@{ id = "$([guid]::NewGuid())"; url = $h.url; event_types = @($h.event_types); client_ids = $null })
            $status = 201
            $reply = @{ id = $hooks[-1].id; secret = 'whsec_test' }
        }
        elseif ($path -eq '/api/v1/webhooks') { $reply = @($hooks) }
        elseif ($path -eq '/api/v1/admin/techlist-draft') {
            $reply = @{ seq = 5; issued_at = $now - 60; expires_at = $now + 86400 * 30; techs = @(@{
                        tech_id = 'tech-1'; client_scope = @('*'); perms = @('shell'); creds = @(@{
                                # A public key made for this test, and the model number of a YubiKey 5 FIPS.
                                cred_id = '0102030405060708090a0b0c0d0e0f10'; alg = -7; aaguid = '73bb0cd4e50249b89c6fb59445bf720b'
                                cose_pubkey = 'a5010203262001215820602a364e990081d270fddc7b4ae128c643ba06f2834bf1fe3fd6fa35d7de488222582022fe55652a91b28776b93350112e0b9c9aa8f22c7b844d17b0a7cc2d0bc54e96' }) }) }
        }
        elseif ($path -eq '/api/v1/admin/rollout') {
            $reply = @{ total_active = 1; latest_release = $(if ($release) { @{ version = $release.version; seq = $release.seq } } else { $null }) }
        }
        elseif ($path -eq '/api/v1/admin/artifacts') {
            $status = 201
            $sum = [Security.Cryptography.SHA256]::Create().ComputeHash($body)
            $reply = @{ sha256_hex = [BitConverter]::ToString($sum).Replace('-', '').ToLower(); size = $body.Length }
        }
        elseif ($path -eq '/api/v1/admin/agents') {
            $at = [DateTimeOffset]::UtcNow.AddMinutes(1).ToString('o')
            $reply = @{ total = 1; agents = @(@{ agent_id = 'agent-1'; hostname = 'TESTPC'; version = '0.3.0'; last_seen = $at; version_reported_at = $at }) }
        }
        elseif ($path -eq '/api/v1/agents/agent-1/actions') {
            [IO.File]::AppendAllText("$Dir/runs.txt", [Text.Encoding]::UTF8.GetString($body) + "`n")
            $status = 202
            $reply = @{ cmd_id = 'run-1' }
        }
        elseif ($path -eq '/api/v1/action-runs/run-1') { $reply = @{ status = 'succeeded'; reason = $null; stages = @(@{ stage = 'steps'; ok = $true; detail = 'done' }) } }
        else { $status = 404 }
        if ($null -ne $reply) { $bytes = [Text.Encoding]::UTF8.GetBytes((ConvertTo-Json -InputObject $reply -Depth 9)) }
        $c.Response.StatusCode = $status
        if ($bytes) { $c.Response.OutputStream.Write($bytes, 0, $bytes.Length) }
        $c.Response.Close()
    }
}

function Get-PublicRoot { [IO.File]::ReadAllText((Join-Path $dirs.stick 'rmm-offline/root.pub')) }

# What the person does at the offline computer.
function Invoke-Offline {
    $kit = Join-Path $dirs.stick 'rmm-offline'
    $global:GuideTest.trips++
    if ($onWindows) {
        $folders = if ($global:GuideTest.trips -eq 1) { @('-NewKeyFolder', $dirs.root, '-CopyFolder', $dirs.copy) } else { @('-KeyFile', (Join-Path $dirs.root 'root.age')) }
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $kit 'offline-sign.ps1') -TestWithNetwork @folders | Write-Host
    }
    else {
        $env:RMM_TEST_WITH_NETWORK = '1'
        $env:RMM_NEW_KEY_FOLDER = $dirs.root
        $env:RMM_COPY_FOLDER = $dirs.copy
        $env:RMM_KEY_FILE = Join-Path $dirs.root 'root.age'
        'yes' | & bash (Join-Path $kit 'offline-sign.sh') | Write-Host
    }
    Assert "offline computer, trip $($global:GuideTest.trips)" ($LASTEXITCODE -eq 0)
}

function Build-Agent {
    $env:RMM_ROOT_PUBKEYS = Get-PublicRoot
    $env:RMM_AGENT_VERSION = '0.3.0'
    try { Invoke-Cargo 'build', '--quiet', '--locked', '-p', 'rmm-agent' } finally { $env:RMM_ROOT_PUBKEYS = $null; $env:RMM_AGENT_VERSION = $null }
    Copy-Item (Join-Path $target "debug/rmm-agent$exe") (Join-Path $dirs.build 'rmm-agent.exe')
    foreach ($f in 'rmm-agent-0.3.0-x64.msi', 'upgrade-test.msi') { [IO.File]::WriteAllText((Join-Path $dirs.build $f), 'not a real installer') }
}

# Question, answer, and what to do before answering. The first match counts.
$answers = [ordered]@{
    'Allow fixes that run scripts' = { $global:GuideTest.scripts }
    'Sign maintenance.recycle-bin' = 'n'
    'Sign patching.install' = { $global:GuideTest.scripts }
    'Sign printing.spooler-restart' = 'n'
    'PSA deployed too' = ''
    'Plug in your everyday YubiKey' = ''
    'Add a backup YubiKey' = 'y'
    'Take out the first YubiKey' = ''
    'Public key of the command key' = $commandKey
    'Key id of the command key' = $commandId
    'Come back with this stick' = { Invoke-Offline; '' }
    'Let the installer finish' = { Build-Agent; '' }
    'Webhook address' = "http://localhost:$Port/api/v1/rmm/webhooks/1"
    'Save this webhook secret' = ''
    'Did the PSA save it' = ''
    'Release a new agent too' = ''
    '^Version ' = ''
    'Paste the token' = 'rmmenr_test'
    'Wait until both VMs' = ''
    'Did both VMs' = 'y'
    'Type yes to sign' = 'yes'
    'Type publish' = 'publish'
    'Do that now' = { $global:GuideTest.scripts }
    'Name of the test PC' = 'TESTPC'
    'Try it on TESTPC' = 'y'
    'Sign in on the test PC' = ''
    '^(Does|Did|Are|Is|If) ' = 'y'
}
# Takes the place of the real one in the guide.
function global:Read-Host {
    param([Parameter(Position = 0)][string]$Prompt, [switch]$AsSecureString)
    $global:GuideAsked++
    if ($global:GuideAsked -gt 200) { throw "The guide keeps asking: $Prompt" }
    foreach ($a in $global:GuideAnswers.GetEnumerator()) {
        if ($Prompt -match $a.Key) {
            $say = if ($a.Value -is [scriptblock]) { "$(& $a.Value)" } else { $a.Value }
            Write-Host "$Prompt : $say" -ForegroundColor Magenta
            if ($AsSecureString) { return (ConvertTo-SecureString $say -AsPlainText -Force) }
            return $say
        }
    }
    throw "No answer for: $Prompt"
}
$global:GuideAnswers = $answers
$global:GuideAsked = 0
$global:GuideTest = @{ scripts = 'n'; trips = 0 }

function Invoke-Guide {
    $global:LASTEXITCODE = 0
    & (Join-Path $PSScriptRoot 'release-guide.ps1') -Rehearsal -Server "http://localhost:$Port" -Psa "http://localhost:$Port" `
        -WorkDir $dirs.work -UsbPath $dirs.stick -BuildDir $dirs.build `
        -CatalogKey "file:$(Join-Path $dirs.keys 'catalog.age')" -ReleaseKey "file:$(Join-Path $dirs.keys 'release.age')"
    Assert 'the guide finished' ($LASTEXITCODE -eq 0)
}
function Get-Log { @(Get-Content (Join-Path $dirs.server 'log.txt')) }

try {
    # A new server: first manifest, first agent, only the fixes without scripts.
    $global:GuideTest.scripts = 'n'
    Invoke-Guide
    $log = Get-Log
    foreach ($kind in 'manifest', 'revocations', 'techlist', 'release') {
        Assert "published the $kind once" (@($log | Where-Object { $_ -eq "PUT /api/v1/trust/$kind" }).Count -eq 1)
    }
    Assert 'published two fixes' (@($log | Where-Object { $_ -eq 'PUT /api/v1/catalog' }).Count -eq 2)
    Assert 'one trip to the offline computer' ($global:GuideTest.trips -eq 1)

    # Later: scripts and patching too. The server is there, the agent is current.
    $global:GuideTest.scripts = 'y'
    Invoke-Guide
    $log = Get-Log
    Assert 'a second trip, for the new capabilities' ($global:GuideTest.trips -eq 2)
    Assert 'five more fixes' (@($log | Where-Object { $_ -eq 'PUT /api/v1/catalog' }).Count -eq 7)
    foreach ($kind in 'revocations', 'techlist', 'release') {
        Assert "did not publish the $kind again" (@($log | Where-Object { $_ -eq "PUT /api/v1/trust/$kind" }).Count -eq 1)
    }
    Assert 'made one webhook' (@($log | Where-Object { $_ -eq 'POST /api/v1/webhooks' }).Count -eq 1)
    $runs = @(Get-Content (Join-Path $dirs.server 'runs.txt'))
    Assert 'looked first, then ran for real' (@($runs -match 'show only').Count -eq 3 -and $runs.Count -eq 9)

    # Once more: nothing is left to do.
    Invoke-Guide
    Assert 'a third run changes nothing' ((@(Get-Log) -match '^(PUT|POST) /api/v1/(trust|catalog|webhooks|admin)').Count -eq (@($log) -match '^(PUT|POST) /api/v1/(trust|catalog|webhooks|admin)').Count)

    # Another root key on the stick is refused.
    $kitDraft = Join-Path $dirs.stick 'rmm-offline/manifest-current.env'
    Assert 'the kit holds the manifest in use' (Test-Path $kitDraft)
    $other = Join-Path $dirs.keys 'other.age'
    & $sign keygen-root --out $other | Out-Null
    $kit = Join-Path $dirs.stick 'rmm-offline'
    Remove-Item (Join-Path $kit 'manifest.env')
    $old = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    if ($onWindows) { & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $kit 'offline-sign.ps1') -TestWithNetwork -KeyFile $other 2>&1 | Out-Null }
    else { $env:RMM_KEY_FILE = $other; 'yes' | & bash (Join-Path $kit 'offline-sign.sh') 2>&1 | Out-Null }
    $code = $LASTEXITCODE
    $ErrorActionPreference = $old
    Assert 'another root key is refused' ($code -ne 0 -and -not (Test-Path (Join-Path $kit 'manifest.env')))
    $leaks = @(Get-ChildItem $dirs.work, $dirs.stick -Recurse -File | Where-Object { $_.Name -eq 'root.age' -or (Select-String -LiteralPath $_.FullName -Pattern 'throwaway key for a test', 'test-token', 'rmmenr_test', 'whsec_test' -SimpleMatch -Quiet) })
    Assert 'no key, passphrase, token or secret was left behind' ($leaks.Count -eq 0)
    Write-Host 'ALL CHECKS PASSED'
}
finally {
    # Stopping the job while it waits for a request takes minutes on Windows.
    try { $null = Invoke-WebRequest "http://localhost:$Port/stop" -UseBasicParsing -TimeoutSec 10 } catch { }
    $null = Wait-Job $server -Timeout 10
    Stop-Job $server
    $why = Receive-Job $server -ErrorAction SilentlyContinue *>&1
    if ($why) { Write-Host "server: $why" }
    Remove-Job $server -Force
    Remove-Item function:global:Read-Host
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}
exit 0
