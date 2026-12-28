<#
.SYNOPSIS
  Runs release-guide.ps1 from a new server to a tried-out fix, with throwaway
  keys and a stand-in for the server. For CI; works in Windows PowerShell 5.1 and pwsh.

.DESCRIPTION
  Answers the guide's questions itself. Not covered: YubiKeys, signing in with
  Azure, installing programs, GitHub (a stand-in answers), and the installer in a VM.
#>
param(
    [int]$Port = 18944,
    # A folder on another drive than the temporary folder, in place of a USB stick.
    [string]$StickBase = $(if ($env:OS -eq 'Windows_NT') { $env:RUNNER_TEMP } else { '/dev/shm' })
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent $PSScriptRoot
$onWindows = $env:OS -eq 'Windows_NT'
$exe = if ($onWindows) { '.exe' } else { '' }
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repo 'target' }
$sign = Join-Path $target "release/rmm-sign$exe"
$name = "guide-$([guid]::NewGuid().ToString('N').Substring(0, 8))"
$work = Join-Path ([IO.Path]::GetTempPath()) $name
$dirs = @{}
foreach ($d in 'work', 'stick', 'root', 'copy', 'build', 'server', 'keys') {
    $dirs[$d] = Join-Path $work $d
    if ($d -eq 'stick') { $dirs[$d] = Join-Path $StickBase $name }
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
        elseif ($path -like '/api/v1/webhooks/*/rotate') { $reply = @{ secret = 'whsec_test' } }
        elseif ($path -eq '/api/v1/webhooks') { $reply = @($hooks) }
        elseif ($path -eq '/api/v1/admin/techlist-draft') {
            $reply = [IO.File]::ReadAllText("$Dir/techlist-draft.json") | ConvertFrom-Json
        }
        elseif ($path -eq '/api/v1/admin/rollout') {
            $number = if (Test-Path "$Dir/release-number.txt") { [long][IO.File]::ReadAllText("$Dir/release-number.txt") } elseif ($release) { $release.seq }
            $reply = @{ total_active = 1; latest_release = $(if ($release) { @{ version = $release.version; seq = $number } } else { $null }) }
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

# The list that the server drafts: one technician with one hardware key.
function Set-TechDraft([long]$Seq, [string]$CredId, [string]$Id = 'tech-1') {
    $now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    $key = @{
        # A public key made for this test, and the model number of a YubiKey 5 FIPS.
        cred_id = $CredId; alg = -7; aaguid = '73bb0cd4e50249b89c6fb59445bf720b'
        cose_pubkey = 'a5010203262001215820602a364e990081d270fddc7b4ae128c643ba06f2834bf1fe3fd6fa35d7de488222582022fe55652a91b28776b93350112e0b9c9aa8f22c7b844d17b0a7cc2d0bc54e96'
    }
    $list = @{ seq = $Seq; issued_at = $now - 60; expires_at = $now + 86400 * 3650
        techs = @(@{ tech_id = $Id; client_scope = @('*'); perms = @('shell'); creds = @($key) }) }
    [IO.File]::WriteAllText((Join-Path $dirs.server 'techlist-draft.json'), (ConvertTo-Json $list -Depth 9))
}
Set-TechDraft 9000000000000 '0102030405060708090a0b0c0d0e0f10'

function Get-PublicRoot { [IO.File]::ReadAllText((Join-Path $dirs.stick 'rmm-offline/root.pub')) }

# Runs the script on the stick, as the offline computer would.
function Start-Offline([string]$NewKeys, [string]$Copy, [string]$Key, [string]$Say = 'yes') {
    $kit = Join-Path $dirs.stick 'rmm-offline'
    $old = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        if ($onWindows) {
            $folders = if ($Key) { @('-KeyFile', $Key) } else { @('-NewKeyFolder', $NewKeys, '-CopyFolder', $Copy) }
            & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $kit 'offline-sign.ps1') -TestWithNetwork @folders 2>&1 | ForEach-Object { "$_" } | Write-Host
        }
        else {
            $env:RMM_TEST_WITH_NETWORK = '1'
            $env:RMM_NEW_KEY_FOLDER = $NewKeys
            $env:RMM_COPY_FOLDER = $Copy
            $env:RMM_KEY_FILE = $Key
            $Say | & bash (Join-Path $kit 'offline-sign.sh') 2>&1 | ForEach-Object { "$_" } | Write-Host
        }
        $global:GuideTest.offline = $LASTEXITCODE -eq 0
    }
    finally { $ErrorActionPreference = $old }
}
function Test-NothingSigned { -not $global:GuideTest.offline -and -not (Test-Path (Join-Path $dirs.stick 'rmm-offline/manifest.env')) }

# What the person does at the offline computer, with a few mistakes first.
function Invoke-Offline {
    $global:GuideTest.trips++
    $rootFile = Join-Path $dirs.root 'root.age'
    if ($global:GuideTest.trips -eq 1) {
        Start-Offline $dirs.stick $dirs.copy
        Assert 'offline: key folder 1' ((Test-NothingSigned) -and @(Get-ChildItem $dirs.stick -Recurse -Filter '*.age').Count -eq 0)
        Start-Offline $dirs.root $dirs.stick
        Assert 'offline: key folder 2' ((Test-NothingSigned) -and @(Get-ChildItem $dirs.stick -Recurse -Filter '*.age').Count -eq 0)
        if (-not $onWindows) {
            Start-Offline $dirs.root $dirs.copy '' 'no'
            Assert 'offline: answered no' (Test-NothingSigned)
        }
        Start-Offline $dirs.root $dirs.copy
        Assert 'offline: signed' $global:GuideTest.offline
        $first = Get-PublicRoot
        Start-Offline $dirs.root $dirs.copy
        Assert 'offline: signed again with the same key' ($global:GuideTest.offline -and (Get-PublicRoot) -eq $first)
        throw 'closed at the offline computer'
    }
    Start-Offline '' '' $rootFile
    Assert "offline: trip $($global:GuideTest.trips)" $global:GuideTest.offline
    [IO.File]::Copy($rootFile, (Join-Path $dirs.stick 'other name.age'))
}

function Build-Agent {
    $env:RMM_ROOT_PUBKEYS = Get-PublicRoot
    $env:RMM_AGENT_VERSION = '0.3.0'
    try { Invoke-Cargo 'build', '--quiet', '--locked', '-p', 'rmm-agent' } finally { $env:RMM_ROOT_PUBKEYS = $null; $env:RMM_AGENT_VERSION = $null }
    Copy-Item (Join-Path $target "debug/rmm-agent$exe") (Join-Path $dirs.build 'rmm-agent.exe')
    foreach ($f in 'rmm-agent-0.3.0-x64.msi', 'upgrade-test.msi') { [IO.File]::WriteAllText((Join-Path $dirs.build $f), 'not a real installer') }
}

# Closes the guide at a question, the first time.
function Stop-Once([string]$Where) {
    if ($global:GuideTest.stops -notcontains $Where) { $global:GuideTest.stops += $Where; throw "closed at the $Where" }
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
    'Is that exactly what you wrote down' = 'y'
    'Go on with the first manifest' = ''
    'Do you know who made' = { $global:GuideTest.known }
    'Let the installer finish' = { Stop-Once 'installer'; Build-Agent; '' }
    'Webhook address' = "http://localhost:$Port/api/v1/rmm/webhooks/1"
    'Save this webhook secret' = { Stop-Once 'webhook'; '' }
    'Did the PSA save it' = ''
    'The server says that the last release' = ''
    'The build failed' = 'y'
    'main has changed since' = 'n'
    'Go on with agent' = { $global:GuideTest.goOn }
    'Release a new agent too' = ''
    '^Version ' = ''
    'Paste the token' = 'rmmenr_test'
    'Wait until both VMs' = { if ($global:GuideTest.swap) { [IO.File]::AppendAllText($global:GuideTest.swap, 'x') }; '' }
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
# Takes the place of the GitHub CLI: one build, of the newest commit.
function global:gh {
    $global:LASTEXITCODE = 0
    $line = $args -join ' '
    $t = $global:GuideTest
    $t.gh += $line
    switch -Wildcard ($line) {
        'api user*' { if ($t.signedIn) { 'owner' } else { 'not signed in'; $global:LASTEXITCODE = 1 } }
        'auth login*' { $t.signedIn = $true }
        'auth logout*' { $t.signedIn = $false }
        'variable set RMM_ROOT_PUBKEYS*' { $t.key = $args[-1] }
        'run list*' { '[' + ((@(7) + @(8..10 | Select-Object -First $t.builds) | ForEach-Object { "{`"databaseId`":$_,`"headSha`":`"$($t.commit)`"}" }) -join ',') + ']' }
        'workflow run*' { $t.builds++ }
        'run watch*' { if ($t.builds -eq 2) { 'the build failed'; $global:LASTEXITCODE = 1 } }
        'run download*' { Copy-Item -LiteralPath $t.build -Destination $args[-1] -Recurse }
        'attestation verify*' { if ((Get-FileHash -LiteralPath $args[2]).Hash -notin $t.vouched) { 'no attestation'; $global:LASTEXITCODE = 1 } }
        default { "unexpected: gh $line"; $global:LASTEXITCODE = 1 }
    }
}
$global:GuideAnswers = $answers
$global:GuideAsked = 0
$global:GuideTest = @{ scripts = 'n'; trips = 0; known = 'y'; stops = @(); goOn = 'y'; offline = $false
    signedIn = $false; swap = ''; gh = @(); builds = 0; key = ''; vouched = @(); build = $dirs.build; commit = (& git -C $repo rev-parse HEAD) }

# Runs the guide. With -Stops it has to stop with that message.
function Invoke-Guide([string]$Stops, [string]$Version, [hashtable]$More = @{}) {
    $global:LASTEXITCODE = 0
    $global:GuideAsked = 0
    $said = @(& (Join-Path $PSScriptRoot 'release-guide.ps1') -Rehearsal -Server "http://localhost:$Port" -Psa "http://localhost:$Port" `
            -WorkDir $dirs.work -UsbPath $dirs.stick -AgentVersion $Version @More `
            -CatalogKey "file:$(Join-Path $dirs.keys 'catalog.age')" -ReleaseKey "file:$(Join-Path $dirs.keys 'release.age')" 6>&1 |
            ForEach-Object { Write-Host $_; "$_" }) -join "`n"
    $global:GuideTest.said = $said
    if ($Stops) { Assert "the guide stopped: $Stops" ($LASTEXITCODE -eq 1 -and $said -match "Stopped: .*$Stops") }
    else { Assert 'the guide finished' ($LASTEXITCODE -eq 0) }
}
function Get-Log { @(Get-Content (Join-Path $dirs.server 'log.txt')) }

try {
    # A new server: first manifest, first agent, only the fixes without scripts.
    $global:GuideTest.scripts = 'n'
    Invoke-Guide -Stops 'closed at the offline computer'
    Invoke-Guide -Stops 'closed at the installer'
    $newest = $global:GuideTest.commit
    $global:GuideTest.commit = 'a' * 40
    Invoke-Guide -Stops 'newer than the code on this PC'
    Assert 'signed out of GitHub after a stop' (-not $global:GuideTest.signedIn)
    $global:GuideTest.commit = $newest
    Invoke-Guide -Stops 'was not built'
    Invoke-Guide -Stops 'did not vouch that rmm-agent.exe'
    $global:GuideTest.vouched = @(Get-ChildItem $dirs.build -File | ForEach-Object { (Get-FileHash -LiteralPath $_.FullName).Hash })
    $exe = Join-Path $dirs.work 'agent-0.3.0/rmm-agent.exe'
    $global:GuideTest.swap = $exe
    Invoke-Guide -Stops 'is not the file that was checked'
    $global:GuideTest.swap = ''
    Copy-Item -LiteralPath (Join-Path $dirs.build 'rmm-agent.exe') -Destination $exe -Force
    Assert 'signed out of GitHub after the build' (-not $global:GuideTest.signedIn)
    Assert 'signed in without giving it to git' ($global:GuideTest.gh -contains 'auth login --hostname github.com --git-protocol ssh --skip-ssh-key --web')
    $global:GuideTest.signedIn = $true
    Invoke-Guide
    Assert 'kept a GitHub sign-in that was there before' $global:GuideTest.signedIn
    Assert 'started three builds, with the root public key' ($global:GuideTest.builds -eq 3 -and $global:GuideTest.key -eq (Get-PublicRoot))
    $checks = @($global:GuideTest.gh -like 'attestation verify*' | Select-Object -Last 3)
    $want = "--repo ace027/custom-rmm --signer-workflow ace027/custom-rmm/.github/workflows/build-agent.yml --source-ref refs/heads/main --source-digest $($global:GuideTest.commit) --deny-self-hosted-runners"
    Assert 'asked where each file came from' ($checks.Count -eq 3 -and @($checks | Where-Object { -not $_.EndsWith($want) }).Count -eq 0)
    $log = Get-Log
    foreach ($kind in 'manifest', 'revocations', 'techlist', 'release') {
        Assert "published the $kind once" (@($log | Where-Object { $_ -eq "PUT /api/v1/trust/$kind" }).Count -eq 1)
    }
    Assert 'published two fixes' (@($log | Where-Object { $_ -eq 'PUT /api/v1/catalog' }).Count -eq 2)
    Assert 'one trip to the offline computer' ($global:GuideTest.trips -eq 1)

    # Later: scripts and patching too. The server is there, the agent is current.
    $manifest = Join-Path $dirs.server 'manifest.env'
    Copy-Item $manifest (Join-Path $dirs.keys 'manifest-1.env')
    $global:GuideTest.scripts = 'y'
    Invoke-Guide -Stops 'The root key is on this stick'
    Invoke-Guide -Stops 'The root key is on this stick'
    Remove-Item (Join-Path $dirs.stick 'other name.age')
    Invoke-Guide -Stops 'closed at the webhook'
    Invoke-Guide
    $log = Get-Log
    Assert 'a second trip, for the new capabilities' ($global:GuideTest.trips -eq 2)
    Assert 'five more fixes' (@($log | Where-Object { $_ -eq 'PUT /api/v1/catalog' }).Count -eq 7)
    foreach ($kind in 'revocations', 'techlist', 'release') {
        Assert "did not publish the $kind again" (@($log | Where-Object { $_ -eq "PUT /api/v1/trust/$kind" }).Count -eq 1)
    }
    Assert 'made another webhook secret' (@($log -like 'POST /api/v1/webhooks/*/rotate').Count -eq 1)
    Assert 'made one webhook' (@($log | Where-Object { $_ -eq 'POST /api/v1/webhooks' }).Count -eq 1)
    $runs = @(Get-Content (Join-Path $dirs.server 'runs.txt'))
    Assert 'looked first, then ran for real' (@($runs -match 'show only').Count -eq 3 -and $runs.Count -eq 9)

    # Once more: nothing is left to do.
    Invoke-Guide
    Assert 'a third run changes nothing' ((@(Get-Log) -match '^(PUT|POST) /api/v1/(trust|catalog|webhooks|admin)').Count -eq (@($log) -match '^(PUT|POST) /api/v1/(trust|catalog|webhooks|admin)').Count)

    # A changed technician list is shown, and only signed when it is expected.
    Set-TechDraft 9000000000001 'ff02030405060708090a0b0c0d0e0f10'
    $global:GuideTest.known = 'n'
    Invoke-Guide -Stops 'Nothing was signed'
    Assert 'showed the change' ($global:GuideTest.said -match 'CHANGED: tech-1' -and $global:GuideTest.said -match '\+ hardware key ff02' -and $global:GuideTest.said -match '- hardware key 0102')
    $global:GuideTest.known = 'y'
    Invoke-Guide
    Assert 'published the change' (@(Get-Log | Where-Object { $_ -eq 'PUT /api/v1/trust/techlist' }).Count -eq 2)

    $lines = @(& $sign inspect (Join-Path $dirs.server 'techlist.env'))
    $list = $lines[[array]::IndexOf($lines, '{')..($lines.Count - 1)] -join "`n" | ConvertFrom-Json
    Assert 'the list has the number and dates of this PC' ($list.seq -eq 2 -and $list.expires_at - $list.issued_at -le 31 * 86400)
    Set-TechDraft 3 'ff02030405060708090a0b0c0d0e0f10' "tech-1`rtech-2"
    Invoke-Guide -Stops 'odd characters'
    Set-TechDraft 3 'ff02030405060708090a0b0c0d0e0f10'
    $number = Join-Path $dirs.server 'release-number.txt'
    [IO.File]::WriteAllText($number, '9000000000000')
    Invoke-Guide -Version '0.4.0' -Stops 'release number on the server is not what you expect'
    Remove-Item $number

    # An agent with a second root key, before anything in it runs.
    $two = Join-Path $dirs.keys 'two'
    $null = New-Item -ItemType Directory -Path $two
    [IO.File]::WriteAllText((Join-Path $two 'rmm-agent.exe'), "$('ab' * 32),$(Get-PublicRoot)")
    foreach ($f in 'rmm-agent-0.4.0-x64.msi', 'upgrade-test.msi') { [IO.File]::WriteAllText((Join-Path $two $f), 'x') }
    $global:GuideTest.vouched += @(Get-ChildItem $two -File | ForEach-Object { (Get-FileHash -LiteralPath $_.FullName).Hash })
    Invoke-Guide -Version '0.4.0' -More @{ BuildDir = $two } -Stops 'trusts another root key'
    $global:GuideTest.goOn = 'n'

    # What the server hands out is checked.
    $other = Join-Path $dirs.keys 'other.age'
    & $sign keygen-root --out $other | Out-Null
    foreach ($kind in 'techlist', 'revocations', 'manifest') {
        $file = Join-Path $dirs.server "$kind.env"
        $good = [IO.File]::ReadAllBytes($file)
        $json = Join-Path $dirs.keys "$kind.json"
        $lines = @(& $sign inspect $file)
        [IO.File]::WriteAllText($json, ($lines[[array]::IndexOf($lines, '{')..($lines.Count - 1)] -join "`n"))
        & $sign sign --type $kind --in $json --backend "file:$other" --out $file --yes --force | Out-Null
        Invoke-Guide -Stops "$kind document on the server is not signed"
        Remove-Item $file
        Invoke-Guide -Stops "old copy of the $kind \(none\)"
        [IO.File]::WriteAllBytes($file, $good)
    }
    $good = [IO.File]::ReadAllBytes($manifest)
    Copy-Item (Join-Path $dirs.keys 'manifest-1.env') $manifest -Force
    Invoke-Guide -Stops 'old copy of the manifest \(number 1\)'
    [IO.File]::WriteAllBytes($manifest, $good)
    $settings = Join-Path $dirs.work 'settings.json'
    $saved = [IO.File]::ReadAllText($settings)
    $changed = $saved | ConvertFrom-Json
    $changed.seen_blocked = @('ab' * 32)
    [IO.File]::WriteAllText($settings, (ConvertTo-Json $changed -Depth 9))
    Invoke-Guide -Stops 'list of blocked files lost 1'
    [IO.File]::WriteAllText($settings, $saved)

    # The offline computer refuses another root key, and a key on the stick itself.
    $kit = Join-Path $dirs.stick 'rmm-offline'
    Remove-Item (Join-Path $kit 'manifest.env')
    Start-Offline '' '' $other
    Assert 'offline: another root key' (Test-NothingSigned)
    $onStick = Join-Path $dirs.stick 'root.age'
    Copy-Item (Join-Path $dirs.root 'root.age') $onStick
    Start-Offline '' '' $onStick
    Assert 'offline: key folder 3' (Test-NothingSigned)
    Remove-Item $onStick
    $leaks = @(Get-ChildItem $dirs.work, $dirs.stick -Recurse -File | Where-Object { $_.Name -like '*.age' -or (Select-String -LiteralPath $_.FullName -Pattern 'throwaway key for a test', 'test-token', 'rmmenr_test', 'whsec_test' -SimpleMatch -Quiet) })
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
    Remove-Item function:global:Read-Host, function:global:gh
    Remove-Item -LiteralPath $work, $dirs.stick -Recurse -Force -ErrorAction SilentlyContinue
}
exit 0
