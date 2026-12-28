<#
.SYNOPSIS
  Guides an agent release from start to finish: servers, trust manifest, build,
  signatures, upload and the test PC.

.DESCRIPTION
  Run it on a Windows PC, from a checkout of main: double-click
  scripts\release-guide.cmd. It does every step it can and stops only for what a
  person has to do. Each step first looks at what is already done, so it can be
  closed and started again at any time. See docs/runbooks/sign-one-click-fixes.md.

  It never stores a PIN, passphrase or access token. The root key never comes to
  this computer: offline-sign.ps1 or .sh uses it on one without a network.
#>
param(
    [string]$Server,
    [string]$Psa,
    # Version of the agent to release. Asked for when left out.
    [string]$AgentVersion,
    # The agent comes from GitHub's "Build agent" workflow. Instead: a folder with its download, or a build on this PC.
    [string]$BuildDir,
    [switch]$BuildHere,
    # Where drafts, signatures and builds go.
    [string]$WorkDir = (Join-Path ([Environment]::GetFolderPath('UserProfile')) 'rmm-release'),
    # The folder on the USB stick for the offline computer. Asked for when left out.
    [string]$UsbPath,
    # rmm-sign for Linux, when the offline computer runs Linux.
    [string]$LinuxSigner,
    # For a rehearsal against a development server with throwaway keys.
    [string]$ReleaseKey = 'card',
    [string]$CatalogKey = 'card',
    [switch]$Rehearsal
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Net.Http
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

$Repo = Split-Path -Parent $PSScriptRoot
$OnWindows = $env:OS -eq 'Windows_NT'
# Whether pages, folders and the clipboard can be used.
$Desktop = $OnWindows -and -not $Rehearsal
$Exe = if ($OnWindows) { '.exe' } else { '' }
$Day = 86400
$Repository = 'ace027/custom-rmm'
$Workflow = 'build-agent.yml'
# The first agent with scripts, disk cleanup and patching.
$FirstVersion = '0.3.0'
$ScriptCapability = 'script'
# Only signed when asked for, and why someone may not want it.
$Optional = @{
    'maintenance.recycle-bin'  = 'Permanently deletes files that people threw away 30 or more days ago.'
    'patching.install'         = 'Turns on installing Windows updates. Still nothing installs until an admin confirms a schedule.'
    'printing.spooler-restart' = 'Clears a stuck print queue. Waiting print jobs are lost.'
}
$WebhookEvents = 'device.created', 'device.updated', 'device.online', 'device.offline',
'action_run.queued', 'action_run.updated', 'action_run.finished', 'patch_run.finished', 'ticket.requested'
$SettingsFile = Join-Path $WorkDir 'settings.json'
$Report = Join-Path $WorkDir 'report.txt'

# ---------------------------------------------------------------- talking

# Some text comes from the server, so nothing in it may move the cursor.
function Say([string]$Text, [string]$Color = 'Gray') {
    Write-Host ($Text.Replace("`r`n", "`n") -replace '[\x00-\x09\x0b-\x1f\x7f-\x9f]', '?') -ForegroundColor $Color
}
function Title([string]$Text) { Write-Host ''; Say "== $Text ==" 'Cyan' }
function Good([string]$Text) { Say "  OK  $Text" 'Green'; Note "OK    $Text" }
function Warn([string]$Text) { Say "  !   $Text" 'Yellow'; Note "NOTE  $Text" }
function Note([string]$Text) { [IO.File]::AppendAllText($Report, "$(Get-Date -Format 'yyyy-MM-dd HH:mm')  $Text`r`n") }
function Wait-Enter([string]$Text) { $null = Read-Host "`n>>> $Text, then press Enter" }

function Ask([string]$Question, [bool]$Default) {
    while ($true) {
        $a = "$(Read-Host "$Question [$(if ($Default) { 'Y/n' } else { 'y/N' })]")".Trim().ToLower()
        if ($a -eq '') { return $Default }
        if ($a -in 'y', 'yes') { return $true }
        if ($a -in 'n', 'no') { return $false }
    }
}

function Open-Page([string]$Url) {
    Say "  $Url"
    if ($Desktop) { try { Start-Process $Url } catch { } }
}

# ---------------------------------------------------------------- files and settings

function Save-Text([string]$Path, [string]$Text) {
    # No byte order mark: rmm-sign does not read one.
    [IO.File]::WriteAllText($Path, $Text, (New-Object Text.UTF8Encoding($false)))
}
function Save-Json([string]$Path, $Value) { Save-Text $Path (ConvertTo-Json -InputObject $Value -Depth 20) }
function Read-Json([string]$Path) { [IO.File]::ReadAllText($Path) | ConvertFrom-Json }
function Get-Now { [DateTimeOffset]::UtcNow.ToUnixTimeSeconds() }
function Get-Sha256([string]$Path) { (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLower() }

function Get-Setting([string]$Name) {
    if ($script:Settings.PSObject.Properties[$Name]) { $script:Settings.$Name } else { $null }
}
function Set-Setting([string]$Name, $Value) {
    $script:Settings | Add-Member -NotePropertyName $Name -NotePropertyValue $Value -Force
    Save-Json $SettingsFile $script:Settings
}

# ---------------------------------------------------------------- programs

# Runs a program and returns its lines. Fails with its output when it fails.
function Invoke-Tool([string]$Program, [string[]]$Arguments, [switch]$Show) {
    $old = $ErrorActionPreference
    # Windows PowerShell turns a program's messages into errors otherwise.
    $ErrorActionPreference = 'Continue'
    try {
        $lines = @(& $Program @Arguments 2>&1 | ForEach-Object {
                $line = "$_"
                if ($Show) { Write-Host "  $line" }
                $line
            })
        $code = $LASTEXITCODE
    }
    finally { $ErrorActionPreference = $old }
    if ($code -ne 0) { throw "$(Split-Path -Leaf $Program) $($Arguments[0]) failed:`n$(($lines | Select-Object -Last 15) -join "`n")" }
    , $lines
}

function Test-Program([string]$Name) { [bool](Get-Command $Name -ErrorAction SilentlyContinue) }

function Update-Path {
    $parts = foreach ($scope in 'Machine', 'User') { [Environment]::GetEnvironmentVariable('Path', $scope) }
    $parts += (Join-Path $env:USERPROFILE '.dotnet\tools'), (Join-Path $env:USERPROFILE '.cargo\bin')
    $env:Path = $parts -join ';'
}

function Test-BuildTools {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    (Test-Path -LiteralPath $vswhere) -and
    [bool](& $vswhere -products '*' -latest -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath)
}

function Install-Tools {
    if (-not $OnWindows) { return }
    $missing = @()
    if (-not (Test-Program 'cargo')) { $missing += , @('Rust', 'Rustlang.Rustup') }
    if (-not (Test-BuildTools)) { $missing += , @('Visual Studio Build Tools (several GB)', 'Microsoft.VisualStudio.2022.BuildTools') }
    if (-not $BuildHere -and -not (Test-Program 'gh')) { $missing += , @('GitHub CLI', 'GitHub.cli') }
    if ($BuildHere -and -not (Test-Program 'wix') -and -not (Test-Program 'dotnet')) { $missing += , @('.NET SDK', 'Microsoft.DotNet.SDK.8') }
    if (-not $env:RMM_ADMIN_TOKEN -and -not (Test-Program 'az')) { $missing += , @('Azure CLI (signs you in)', 'Microsoft.AzureCLI') }
    if ($missing.Count -gt 0) {
        Say "Missing on this PC: $(($missing | ForEach-Object { $_[0] }) -join ', ')"
        if (-not (Ask 'Install them now?' $true)) { throw 'The guide needs these programs.' }
        foreach ($m in $missing) {
            $arguments = @('install', '--exact', '--id', $m[1], '--accept-source-agreements', '--accept-package-agreements')
            if ($m[1] -like '*BuildTools') {
                $arguments += '--override', '--wait --passive --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended'
            }
            $null = Invoke-Tool 'winget' $arguments -Show
        }
        Update-Path
    }
    if ($BuildHere -and -not (Test-Program 'wix')) {
        $null = Invoke-Tool 'dotnet' @('tool', 'install', '--global', 'wix', '--version', '5.0.2') -Show
        Update-Path
    }
    if ($BuildHere) { $null = Invoke-Tool 'wix' @('extension', 'add', '--global', 'WixToolset.Util.wixext/5.0.2') }
}

function Confirm-Checkout {
    if ($Rehearsal) { return }
    $null = Invoke-Tool 'git' @('-C', $Repo, 'fetch', '--quiet', 'origin', 'main')
    if ((Invoke-Tool 'git' @('-C', $Repo, 'status', '--porcelain')).Count -gt 0) {
        throw "The checkout in $Repo has changed files. Make a fresh clone, so that you sign exactly what was reviewed."
    }
    $head = (Invoke-Tool 'git' @('-C', $Repo, 'rev-parse', 'HEAD'))[0]
    $main = (Invoke-Tool 'git' @('-C', $Repo, 'rev-parse', 'origin/main'))[0]
    if ($head -ne $main) {
        $null = Invoke-Tool 'git' @('-C', $Repo, 'checkout', '--quiet', '--detach', 'origin/main')
        Say 'Moved to the newest main. Start the guide again, so that it runs its newest version.' 'Yellow'
        exit 0
    }
}

# ---------------------------------------------------------------- the servers

$script:Http = New-Object Net.Http.HttpClient
$script:Http.Timeout = [TimeSpan]::FromMinutes(15)
$script:Token = $null

function Get-TokenExpiry([string]$Token) {
    try {
        $part = $Token.Split('.')[1].Replace('-', '+').Replace('_', '/')
        $part = $part.PadRight([int][Math]::Ceiling($part.Length / 4) * 4, '=')
        [long]([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($part)) | ConvertFrom-Json).exp
    }
    catch { 0 }
}

# Only the token: the Azure CLI may also print warnings.
function Read-AzToken([string[]]$Arguments) {
    $line = @((Invoke-Tool 'az' $Arguments) -match '^ey[\w-]+\.[\w-]+\.[\w-]+$')
    if ($line.Count -ne 1) { throw 'The Azure CLI gave no access token.' }
    $line[0]
}

function Get-Token {
    if ($env:RMM_ADMIN_TOKEN) { return $env:RMM_ADMIN_TOKEN }
    if ($script:Token -and (Get-TokenExpiry $script:Token) -gt (Get-Now) + 300) { return $script:Token }
    $tenant = Get-Setting 'tenant'
    $app = Get-Setting 'rmm_app_id'
    if (-not $tenant -or -not $app) {
        Say 'To sign you in, the guide needs two ids from Entra. They are also in the server settings (RMM_ENTRA_TENANT_ID and RMM_ENTRA_AUDIENCE).'
        $tenant = (Read-Host 'Tenant id').Trim()
        $app = (Read-Host 'Application (client) id of "RMM API"').Trim()
        Set-Setting 'tenant' $tenant
        Set-Setting 'rmm_app_id' $app
    }
    $scope = "api://$app/access_as_user"
    $get = @('account', 'get-access-token', '--tenant', $tenant, '--scope', $scope, '--query', 'accessToken', '--output', 'tsv')
    try {
        try { $script:Token = Read-AzToken $get }
        catch {
            Say 'A browser window opens. Sign in with your RMM admin account.'
            $null = Invoke-Tool 'az' @('login', '--tenant', $tenant, '--scope', $scope, '--allow-no-subscriptions', '--output', 'none')
            $script:Token = Read-AzToken $get
        }
    }
    catch {
        Say "$_"
        Say 'If it says that consent or permission is missing, do this once in Entra: App registrations > RMM API > Expose an API >'
        Say 'Add a client application, id 04b07795-8ddb-461a-9bbe-02f9e1bf7b46 (the Azure CLI), tick access_as_user, save.'
        Say 'Then start the guide again. You can also paste an admin access token now.'
        $script:Token = (New-Object Net.NetworkCredential('', (Read-Host 'Access token (or Enter to stop)' -AsSecureString))).Password
        if (-not $script:Token) { throw 'Not signed in.' }
    }
    $script:Token
}

# One request. The caller looks at Status; -Expect fails on any other one.
function Invoke-Api([string]$Method, [string]$Path, $Json, [string]$File, [int[]]$Expect) {
    $request = New-Object Net.Http.HttpRequestMessage((New-Object Net.Http.HttpMethod($Method)), "$($script:Server)$Path")
    $request.Headers.Authorization = New-Object Net.Http.Headers.AuthenticationHeaderValue('Bearer', (Get-Token))
    $stream = $null
    try {
        if ($File) {
            $stream = [IO.File]::OpenRead($File)
            $request.Content = New-Object Net.Http.StreamContent($stream)
            $request.Content.Headers.ContentType = 'application/octet-stream'
        }
        elseif ($null -ne $Json) {
            $body = ConvertTo-Json -InputObject $Json -Depth 20 -Compress
            $request.Content = New-Object Net.Http.StringContent($body, [Text.Encoding]::UTF8, 'application/json')
        }
        $response = $script:Http.SendAsync($request).GetAwaiter().GetResult()
        $bytes = $response.Content.ReadAsByteArrayAsync().GetAwaiter().GetResult()
    }
    finally { if ($stream) { $stream.Dispose() } }
    $r = [pscustomobject]@{ Status = [int]$response.StatusCode; Bytes = $bytes; Text = [Text.Encoding]::UTF8.GetString($bytes) }
    if ($Expect -and $r.Status -notin $Expect) {
        $hint = switch ($r.Status) {
            401 { ' The sign-in was not accepted.' }
            403 { ' Your account needs the RMM Admin role.' }
            default { '' }
        }
        throw "$Method $Path answered $($r.Status).$hint $($r.Text)"
    }
    $r
}
function Get-Api([string]$Path) { (Invoke-Api 'GET' $Path -Expect 200).Text | ConvertFrom-Json }

function Test-Url([string]$Url) {
    try { [int]$script:Http.GetAsync($Url).GetAwaiter().GetResult().StatusCode -eq 200 } catch { $false }
}

function Get-Address([string]$Name, [string]$Given, [string]$Question) {
    $url = if ($Given) { $Given } else { Get-Setting $Name }
    $scheme = if ($Rehearsal) { 'https?' } else { 'https' }
    while ($url -notmatch "^${scheme}://[A-Za-z0-9.-]+(:\d+)?/?`$") { $url = (Read-Host $Question).Trim() }
    $url = $url.TrimEnd('/')
    # What this folder remembers about keys and documents belongs to one server.
    if ($Name -eq 'server' -and (Get-Setting 'server') -and (Get-Setting 'server') -ne $url -and (Get-Setting 'root_key')) {
        throw "$WorkDir belongs to $(Get-Setting 'server'). For another server, start the guide with -WorkDir and another folder."
    }
    Set-Setting $Name $url
    $url
}

# ---------------------------------------------------------------- signed documents

# The document in an envelope, as rmm-sign shows it.
function Read-Envelope([string]$Path) {
    $lines = Invoke-Tool $script:Sign @('inspect', $Path)
    $start = [array]::IndexOf($lines, '{')
    if ($start -lt 0) { throw "$Path holds no document." }
    $lines[$start..($lines.Count - 1)] -join "`n" | ConvertFrom-Json
}

# The server's current document, checked. $null when it has none. The server is
# not trusted: a document must be signed, and not older than one seen before.
function Get-Trust([string]$Kind) {
    $r = Invoke-Api 'GET' "/api/v1/trust/$Kind" -Expect 200, 404, 405
    if ($r.Status -eq 405) { throw 'The RMM server is too old for this guide. Deploy the newest version first, then start again.' }
    $path = Join-Path $WorkDir "$Kind-current.env"
    $document = $null
    if ($r.Status -eq 200) {
        [IO.File]::WriteAllBytes($path, $r.Bytes)
        $document = Read-Envelope $path
        if ($Kind -eq 'manifest' -and -not (Get-Setting 'root_key')) {
            Say "The server says that the root public key is:`n  $(Format-Key $document.root_keys[0])"
            if (-not (Ask 'Is that exactly the one in your key register?' $false)) { throw 'Do not go on. Compare the key register, the agent and the server first.' }
            Set-Setting 'root_key' $document.root_keys[0]
        }
        try {
            if ($Kind -eq 'manifest') { Confirm-Signature $path -AllowExpired }
            else { Confirm-Signature $path (Join-Path $WorkDir 'manifest-current.env') -AllowExpired }
        }
        catch { throw "The $Kind document on the server is not signed by a key that may sign it. Sign nothing, and find out why first. $_" }
    }
    $seen = Get-Setting "seen_$Kind"
    if ($null -ne $seen -and ($null -eq $document -or [long]$document.seq -lt [long]$seen)) {
        $has = if ($document) { "number $($document.seq)" } else { 'none' }
        throw "The server has an old copy of the $Kind ($has). This PC has already seen number $seen. Sign nothing, and find out why first. If the server was restored from a backup, publish $Kind-newest.env from $WorkDir again (docs\runbooks\release.md)."
    }
    if ($Kind -eq 'revocations') {
        $now = @(if ($document) { $document.revoked_hashes })
        $gone = @(Get-Setting 'seen_blocked' | Where-Object { $_ -and $_ -notin $now })
        if ($gone.Count -gt 0) { throw "The server's list of blocked files lost $($gone.Count) file(s) that this PC has seen in it, such as $($gone[0]). Sign nothing, and find out why first." }
        Set-Setting 'seen_blocked' $now
    }
    if ($document) {
        Set-Setting "seen_$Kind" $document.seq
        Copy-Item -LiteralPath $path -Destination (Join-Path $WorkDir "$Kind-newest.env") -Force
    }
    $document
}

function Format-Key([string]$Hex) { ($Hex -replace '....', '$0 ').Trim() }

function Confirm-Signature([string]$Path, [string]$Manifest, [string]$Root = (Get-Setting 'root_key'), [switch]$AllowExpired) {
    $arguments = @('verify', '--roots', $Root, '--root-threshold', '1')
    if ($Manifest) { $arguments += '--manifest', $Manifest }
    if ($AllowExpired) { $arguments += '--allow-expired' }
    $null = Invoke-Tool $script:Sign ($arguments + $Path)
}

function Publish-Trust([string]$Kind, [string]$Path) {
    $null = Invoke-Api 'PUT' "/api/v1/trust/$Kind" -File $Path -Expect 204
    # Reads it back, and remembers it. There is no such route for a release.
    if ($Kind -ne 'release') { $null = Get-Trust $Kind }
    Good "Published the $Kind"
}

# The certified key that signs for a role, from the key that is plugged in.
function Get-SigningKey([string]$Backend, [string]$Role) {
    $id = Get-KeyId $Backend
    $cert = @($script:Manifest.certs | Where-Object { $_.key_id -eq $id })
    if ($cert.Count -eq 0 -or $Role -notin $cert[0].roles) {
        throw "The key that is plugged in ($id) is not allowed to sign the $Role role. Plug in the right YubiKey and start again."
    }
    if ($cert[0].not_after -le (Get-Now)) { throw "The certificate of key $id has expired. It needs a new manifest." }
    $id
}

function Read-Key([string]$Backend) {
    while ($true) {
        try { $text = (Invoke-Tool $script:Sign @('pubkey', '--backend', $Backend)) -join "`n"; break }
        catch {
            if ($Backend -ne 'card') { throw }
            Say "$_"
            Wait-Enter 'Plug in one YubiKey that was set up for signing (docs\runbooks\yubikey-setup.md)'
        }
    }
    if ($text -notmatch 'public_key: ([0-9a-f]{64})') { throw 'rmm-sign printed no public key.' }
    $public = $Matches[1]
    if ($text -notmatch 'key_id: ([0-9a-f]{64})') { throw 'rmm-sign printed no key id.' }
    [pscustomobject]@{ Public = $public; Id = $Matches[1] }
}
function Get-KeyId([string]$Backend) { (Read-Key $Backend).Id }

# ---------------------------------------------------------------- step: servers

function Step-Servers {
    Title 'Servers'
    $script:Server = Get-Address 'server' $Server 'Address of the RMM server (https://...)'
    $script:Psa = Get-Address 'psa' $Psa 'Address of the PSA (https://...)'
    if (-not (Test-Url "$($script:Server)/healthz")) {
        Say "The RMM server does not answer at $($script:Server)/healthz (or this PC does not trust its certificate)."
        if (-not (Ask 'Is it a new server that has never had a trust manifest?' $false)) { throw 'Get the RMM server running, then start again.' }
        $script:IsNew = $true
        return
    }
    Good "The RMM server answers: $($script:Server)"
    if (Test-Url "$($script:Psa)/healthz") { Good "The PSA answers: $($script:Psa)" }
    else { Warn "The PSA does not answer at $($script:Psa)/healthz." }
    # Fails when the sign-in or the server's version is wrong.
    $script:Manifest = Get-Trust 'manifest'
    $script:IsNew = $null -eq $script:Manifest
    $blocks = @((Get-Api '/api/v1/catalog/blocks').blocks | ForEach-Object { $_.name })
    # The list leaves out the patching block, because nobody may use it in an action of their own.
    $lacking = @($script:Definitions | Where-Object { $_.Capability -ne 'patch' } | ForEach-Object { $_.Blocks } | Sort-Object -Unique | Where-Object { $_ -notin $blocks })
    if ($lacking.Count -gt 0) { throw "The RMM server is too old: it does not know $($lacking -join ', '). Deploy the newest version first, then start again." }
    Good 'The RMM server knows everything in this version'
    if (-not (Ask 'Is the newest version of the PSA deployed too?' $true)) { throw 'Deploy the PSA, then start again.' }
    if (-not $script:IsNew -and @($script:Manifest.certs | Where-Object { $_.label -like 'dev *' }).Count -gt 0 -and -not $Rehearsal) {
        throw 'This is a development server. It signs everything itself with throwaway keys, so there is nothing to do here. Give the address of the production server.'
    }
}

# ---------------------------------------------------------------- step: what to sign

function Read-Definitions {
    $script:Definitions = @(Get-ChildItem -LiteralPath (Join-Path $Repo 'catalog') -Filter '*.json' | ForEach-Object {
            $d = Read-Json $_.FullName
            $blocks = foreach ($stage in 'precheck', 'steps', 'verify', 'rollback', 'snapshot') {
                if ($d.PSObject.Properties[$stage]) { @($d.$stage) | Where-Object { $_ } | ForEach-Object { $_.block } }
            }
            [pscustomobject]@{
                Id = $d.id; Version = [int]$d.version; Title = $d.title; Capability = $d.capability; File = $_.FullName
                About = $(if ($d.PSObject.Properties['description']) { $d.description } else { '' })
                Blocks = @($blocks | Sort-Object -Unique)
            }
        })
}

function Step-Choose {
    Title 'What to sign'
    $signed = @{}
    if (-not $script:IsNew) {
        foreach ($item in @((Get-Api '/api/v1/catalog'))) { foreach ($i in @($item)) { $signed["$($i.id) $($i.version)"] = $true } }
    }
    $new = @($script:Definitions | Where-Object { -not $signed["$($_.Id) $($_.Version)"] })
    $scripts = @($new | Where-Object { $_.Capability -eq $ScriptCapability })
    if ($scripts.Count -gt 0) {
        Say "These fixes run a PowerShell script on the PC: $(($scripts | ForEach-Object { $_.Id }) -join ', ')."
        Say 'Only people who may open a SYSTEM shell can start them. Read them in catalog\scripts before you agree.'
        if (-not (Ask 'Allow fixes that run scripts?' $true)) { $new = @($new | Where-Object { $_.Capability -ne $ScriptCapability }) }
    }
    $script:Chosen = @(foreach ($d in $new) {
            if ($Optional.ContainsKey($d.Id)) {
                Say "$($d.Id): $($Optional[$d.Id])"
                if (-not (Ask "Sign $($d.Id)?" $false)) { continue }
            }
            $d
        })
    if ($script:Chosen.Count -eq 0) { Good 'Every action you want is already signed' }
    else { foreach ($d in $script:Chosen) { Say "  - $($d.Id), version $($d.Version): $($d.Title)" } }
}

# ---------------------------------------------------------------- step: webhook

# Puts a secret on the clipboard, but not in the clipboard history or the cloud.
function Copy-Secret([string]$Text) {
    try {
        Add-Type -AssemblyName System.Windows.Forms
        $data = New-Object Windows.Forms.DataObject
        $data.SetText($Text)
        foreach ($name in 'ExcludeClipboardContentFromMonitorProcessing', 'CanIncludeInClipboardHistory', 'CanUploadToCloudClipboard') {
            $data.SetData($name, (New-Object IO.MemoryStream(, [byte[]](0, 0, 0, 0))))
        }
        [Windows.Forms.Clipboard]::SetDataObject($data, $true)
        $true
    }
    catch { $false }
}

function Test-Chosen([string]$Id) { @($script:Chosen | Where-Object { $_.Id -eq $Id }).Count -gt 0 }

function Step-Webhook {
    if (-not (Test-Chosen 'patching.install')) { return }
    Title 'Webhook from the RMM to the PSA'
    $all = @((Get-Api '/api/v1/webhooks') | ForEach-Object { $_ } | Where-Object { $_.url -like '*/api/v1/rmm/webhooks/*' })
    $full = @($all | Where-Object { $have = $_.event_types; @($WebhookEvents | Where-Object { $_ -notin $have }).Count -eq 0 })
    # Set from before the webhook exists until the PSA has its secret.
    $waiting = Get-Setting 'webhook_waiting'
    if ($full.Count -eq 1 -and $all.Count -eq 1 -and -not $waiting) { Good 'The webhook already sends failed updates to the PSA'; return }
    Set-Setting 'webhook_waiting' $true
    if ($full.Count -gt 0) {
        # A run that stopped before the secret was saved: ask for a new one.
        $id = $full[0].id
        $secret = ((Invoke-Api 'POST' "/api/v1/webhooks/$id/rotate" -Expect 200).Text | ConvertFrom-Json).secret
    }
    else {
        $url = if ($all.Count -gt 0) { $all[0].url } else {
            Open-Page "$($script:Psa)/admin/integrations"
            (Read-Host 'Webhook address of the RMM integration in the PSA').Trim()
        }
        $body = @{ url = $url; event_types = $WebhookEvents }
        if ($all.Count -gt 0 -and $all[0].client_ids) { $body.client_ids = @($all[0].client_ids) }
        $made = (Invoke-Api 'POST' '/api/v1/webhooks' -Json $body -Expect 200, 201).Text | ConvertFrom-Json
        $id = $made.id
        $secret = $made.secret
    }
    Open-Page "$($script:Psa)/admin/integrations"
    if ($Desktop -and (Copy-Secret $secret)) {
        Wait-Enter 'The new webhook secret is on your clipboard. Paste it in the RMM integration on that page and save'
        [Windows.Forms.Clipboard]::Clear()
    }
    else { Wait-Enter "Save this webhook secret in the RMM integration on that page: $secret" }
    if (-not (Ask 'Did the PSA save it?' $true)) { throw 'Until the PSA has the new secret, it can miss events from the RMM. Start the guide again: it makes another secret.' }
    Set-Setting 'webhook_waiting' $null
    foreach ($old in $all | Where-Object { $_.id -ne $id }) { $null = Invoke-Api 'DELETE' "/api/v1/webhooks/$($old.id)" -Expect 200, 204 }
    Good 'The webhook now also sends failed updates'
}

# ---------------------------------------------------------------- step: trust manifest

function New-FirstManifest {
    Say 'The first manifest names the keys that may sign. Everyday key first, then a spare one.'
    $certs = @()
    $now = Get-Now
    $until = $now + 390 * $Day
    foreach ($label in 'daily', 'backup') {
        if ($label -eq 'backup') {
            if (-not (Ask 'Add a backup YubiKey? Without one, losing the first means another trip to the offline key.' $true)) { break }
            Wait-Enter 'Take out the first YubiKey and plug in the backup'
        }
        else { Wait-Enter 'Plug in your everyday YubiKey, and no other' }
        # Both are 'card' except in a rehearsal.
        $key = Read-Key $(if ($label -eq 'daily') { $CatalogKey } else { $ReleaseKey })
        if ($key.Id -in @($certs | ForEach-Object { $_.key_id })) { throw 'That is the same YubiKey.' }
        $certs += [pscustomobject]@{
            key_id = $key.Id; pubkey = $key.Public; alg = 'ed25519'; roles = @('techlist', 'catalog', 'release', 'artifact-revoke')
            not_before = $now - 60; not_after = $until; label = "$label YubiKey"
        }
        Say "  $label YubiKey: $($key.Id)"
    }
    Say 'The server makes its own command key. The server installer shows both; so does: sudo mspctl show rmm'
    $public = (Read-Host 'Public key of the command key').Trim()
    $id = (Read-Host 'Key id of the command key').Trim()
    if ($public -notmatch '^[0-9a-f]{64}$') { throw 'A public key has 64 characters, 0-9 and a-f.' }
    $raw = [byte[]]@(for ($i = 0; $i -lt 64; $i += 2) { [Convert]::ToByte($public.Substring($i, 2), 16) })
    $hash = [BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($raw)).Replace('-', '').ToLower()
    if ($hash -ne $id) { throw 'The public key and the key id do not belong together.' }
    $certs += [pscustomobject]@{
        key_id = $id; pubkey = $public; alg = 'ed25519'; roles = @('command'); not_before = $now - 60; not_after = $until; label = 'command key'
    }
    [pscustomobject]@{
        seq = 1; issued_at = $now - 60; expires_at = $until; root_keys = @('ROOT_PUBLIC_KEY'); root_threshold = 1; certs = $certs
        thresholds = [pscustomobject]@{ techlist = 1; catalog = 1; release = 1; 'artifact-revoke' = 1; command = 1 }
        revoked_keys = @(); console_rp_id = ([Uri]$script:Psa).Host; console_origins = @($script:Psa)
        capability_ceiling = @(); revocation_mirrors = @()
    }
}

# A document as text that does not depend on the order of its fields.
function Get-Canonical($Value) {
    if ($Value -is [Management.Automation.PSCustomObject]) {
        $fields = foreach ($p in @($Value.PSObject.Properties | Sort-Object Name)) { "$($p.Name)=$(Get-Canonical $p.Value)" }
        return "{$($fields -join ',')}"
    }
    if ($Value -is [array]) { return "[$(@($Value | ForEach-Object { Get-Canonical $_ }) -join ',')]" }
    ConvertTo-Json "$Value"
}

# The root key must never be in this computer, whatever its file is called.
function Assert-NoRootKey([string]$Stick, [string]$Advice) {
    $places = @($Stick)
    if ($OnWindows) {
        $drive = New-Object IO.DriveInfo([IO.Path]::GetPathRoot((Resolve-Path -LiteralPath $Stick).ProviderPath))
        if ($drive.DriveType -eq 'Removable') { $places += $drive.RootDirectory.FullName }
    }
    if (@(Get-ChildItem -LiteralPath $places -Filter '*.age' -File -Recurse -Force -ErrorAction SilentlyContinue).Count -gt 0) {
        throw "The root key is on this stick. Take the stick out now: that key must never be in a computer with a network. $Advice"
    }
}

function Get-Stick {
    $stick = $UsbPath
    if (-not $stick) {
        if ($OnWindows) {
            Wait-Enter 'Plug in the empty USB stick'
            Get-Volume | Where-Object { $_.DriveType -eq 'Removable' -and $_.DriveLetter } |
                ForEach-Object { Say "  $($_.DriveLetter):\  $($_.FileSystemLabel)" }
        }
        $stick = (Read-Host 'Drive or folder of the USB stick (for example E:\)').Trim()
    }
    if (-not (Test-Path -LiteralPath $stick)) { throw "$stick does not exist." }
    Assert-NoRootKey $stick 'Use another stick.'
    $stick
}

# Puts everything for the offline computer on the stick.
function New-OfflineKit([string]$Kit, $Draft) {
    $null = New-Item -ItemType Directory -Force -Path $Kit
    foreach ($old in 'manifest.env', 'root.pub', 'manifest-current.env') { Remove-Item -LiteralPath (Join-Path $Kit $old) -Force -ErrorAction SilentlyContinue }
    Copy-Item -LiteralPath $script:Sign -Destination (Join-Path $Kit "rmm-sign$Exe") -Force
    if ($LinuxSigner) { Copy-Item -LiteralPath $LinuxSigner -Destination (Join-Path $Kit 'rmm-sign') -Force }
    foreach ($f in 'offline-sign.ps1', 'offline-sign.sh') { Copy-Item -LiteralPath (Join-Path $PSScriptRoot $f) -Destination $Kit -Force }
    # Linux does not run a script with Windows line ends.
    $sh = Join-Path $Kit 'offline-sign.sh'
    Save-Text $sh ([IO.File]::ReadAllText($sh).Replace("`r`n", "`n"))
    Save-Text (Join-Path $Kit 'SIGN.cmd') "@echo off`r`npowershell.exe -NoProfile -ExecutionPolicy Bypass -File `"%~dp0offline-sign.ps1`"`r`npause`r`n"
    if (-not $script:IsNew) { Copy-Item -LiteralPath (Join-Path $WorkDir 'manifest-current.env') -Destination $Kit -Force }
    Save-Json (Join-Path $Kit 'manifest.json') $Draft

    Say ''
    Say 'On the offline computer, with this stick and the one that holds the root key:' 'White'
    Say '  Windows: open rmm-offline on this stick and double-click SIGN.cmd'
    if ($LinuxSigner) { Say '  Linux:   bash offline-sign.sh, in that folder' }
    Say "  rmm-sign fingerprint: $((Get-Sha256 (Join-Path $Kit "rmm-sign$Exe")).Substring(0, 16))$(if ($LinuxSigner) { " (Linux: $((Get-Sha256 $LinuxSigner).Substring(0, 16)))" })"
}

function Test-Signed([string]$Kit) {
    (Test-Path -LiteralPath (Join-Path $Kit 'manifest.env')) -and (Test-Path -LiteralPath (Join-Path $Kit 'root.pub'))
}

# Takes the signed manifest from the stick, if it is exactly the draft.
function Save-Signed([string]$Kit, $Draft, [string]$To) {
    $root = [IO.File]::ReadAllText((Join-Path $Kit 'root.pub')).Trim()
    if ($root -notmatch '^[0-9a-f]{64}$') { throw 'The stick has no root public key.' }
    $known = Get-Setting 'root_key'
    if ($known -and $known -ne $root -and -not $script:IsNew) { throw 'The stick has another root key than last time. Do not go on before you know why.' }
    $returned = Join-Path $WorkDir 'manifest-returned.env'
    Copy-Item -LiteralPath (Join-Path $Kit 'manifest.env') -Destination $returned -Force
    Confirm-Signature $returned -Root $root
    if ($script:IsNew) { $Draft.root_keys = @($root) }
    # Against this computer's draft: the stick may have changed on the way.
    if ((Get-Canonical (Read-Envelope $returned)) -cne (Get-Canonical $Draft)) { throw 'What was signed is not what this computer prepared. It was not published.' }
    if ($script:IsNew) {
        Say 'The stick says that the root public key is:'
        Say "  $(Format-Key $root)" 'White'
        if (-not (Ask 'Is that exactly what you wrote down at the offline computer?' $false)) { throw 'Do not go on: the stick may have been changed on the way.' }
    }
    Set-Setting 'root_key' $root
    Move-Item -LiteralPath $returned -Destination $To -Force
}

function Step-Manifest {
    Title 'Trust manifest'
    $now = Get-Now
    $soon = $now + 45 * $Day
    $needed = @(@('service', 'files.write') + @($script:Chosen | ForEach-Object { $_.Capability }) | Sort-Object -Unique)
    # Kept until the manifest is published, so that a stop on the way costs no second trip.
    $prepared = Join-Path $WorkDir 'manifest-draft.json'
    $signed = Join-Path $WorkDir 'manifest-new.env'
    $next = 1
    $add = $needed
    $ending = @()
    if (-not $script:IsNew) {
        $current = $script:Manifest
        if ($current.root_threshold -ne 1) { throw 'This server needs more than one root signature. The guide cannot do that; follow docs\runbooks\root-ceremony.md.' }
        $next = $current.seq + 1
        $add = @($needed | Where-Object { $_ -notin $current.capability_ceiling })
        $ending = @($current.certs | Where-Object { $_.not_after -lt $soon -and $_.not_after -gt $now })
        if ($add.Count -eq 0 -and $current.expires_at -gt $soon -and $ending.Count -eq 0) {
            Remove-Item -LiteralPath $prepared, $signed -Force -ErrorAction SilentlyContinue
            Good 'The current manifest already allows everything. No trip to the offline key is needed'
            return
        }
    }
    # Whether a manifest from an earlier run still does the job.
    $fits = {
        param($m)
        $m.seq -eq $next -and $m.expires_at -gt $soon -and @($needed | Where-Object { $_ -notin $m.capability_ceiling }).Count -eq 0
    }

    $ready = $false
    if (Test-Path -LiteralPath $signed) {
        $ready = & $fits (Read-Envelope $signed)
        if ($ready) {
            Confirm-Signature $signed
            Say 'The manifest that you signed last time was not published yet. Going on with it.'
        }
    }
    if (-not $ready) {
        $draft = $null
        if (Test-Path -LiteralPath $prepared) {
            $draft = Read-Json $prepared
            if (-not (& $fits $draft)) { $draft = $null }
            elseif ($script:IsNew -and -not (Ask 'Go on with the first manifest that you prepared last time, with the same YubiKeys?' $true)) { $draft = $null }
        }
        if (-not $draft) {
            if ($script:IsNew) { $draft = New-FirstManifest }
            else {
                $draft = Read-Envelope (Join-Path $WorkDir 'manifest-current.env')
                $draft.seq = $next
                $draft.issued_at = $now - 60
                $draft.expires_at = $now + 390 * $Day
                foreach ($c in @($draft.certs | Where-Object { $_.key_id -in @($ending | ForEach-Object { $_.key_id }) })) { $c.not_after = $draft.expires_at }
            }
            $draft.capability_ceiling = @(@($draft.capability_ceiling) + $add)
            Save-Json $prepared $draft
        }
        Say 'This needs one trip to the offline computer, with an empty USB stick to carry the files.'
        if ($add.Count -gt 0) { Say "New in the manifest: $($add -join ', ')" }
        if ($ending.Count -gt 0) { Say "Longer validity for: $(($ending | ForEach-Object { $_.label }) -join ', ')" }
        $stick = Get-Stick
        $kit = Join-Path $stick 'rmm-offline'
        $taken = $false
        if (Test-Signed $kit) {
            # From a trip in an earlier run, or an old one.
            $document = Read-Envelope (Join-Path $kit 'manifest.env')
            if ($document.seq -eq $draft.seq -and $document.issued_at -eq $draft.issued_at) {
                Say 'The stick already has the signed manifest.'
                Save-Signed $kit $draft $signed
                $taken = $true
            }
        }
        if (-not $taken) {
            New-OfflineKit $kit $draft
            Wait-Enter 'Come back with this stick (never with the root key), plug it in'
            Assert-NoRootKey $stick 'Nothing was published. If this was the first manifest, make a new root key: start again, choose new sticks for the key, and destroy this one.'
            if (-not (Test-Signed $kit)) { throw 'Nothing was signed on the stick. Start the guide again: it goes on from here.' }
            Save-Signed $kit $draft $signed
        }
    }

    if ($script:IsNew) {
        $root = Get-Setting 'root_key'
        Say 'The server installer asks for the public key of the offline root key. It is:' 'White'
        Say "  $root"
        Say "On a server that runs already, set RMM_ROOT_PUBKEYS to it and restart."
        Note "Root public key: $root"
        do { Wait-Enter "Let the installer finish. The RMM server has to answer at $($script:Server)/healthz" } until (Test-Url "$($script:Server)/healthz")
    }
    Publish-Trust 'manifest' $signed
    $script:Manifest = Get-Trust 'manifest'
    $script:IsNew = $false
    Remove-Item -LiteralPath $prepared, $signed -Force -ErrorAction SilentlyContinue
}

# ---------------------------------------------------------------- step: agent

# Runs GitHub's "Build agent" workflow and downloads its files. Goes on with a
# build that an earlier run of the guide started.
function Get-GitHubBuild([string]$Dir, [string]$Version, [string]$Commit, [string]$Root) {
    $mark = Join-Path $Dir 'build.json'
    $build = if (Test-Path -LiteralPath $mark) { Read-Json $mark } else { $null }
    if ($build -and ($build.root -ne $Root -or ($build.commit -ne $Commit -and
                -not (Ask "Agent $Version was built from commit $($build.commit.Substring(0, 12)), and main has changed since. Use it anyway?" $false)))) {
        $build = $null
    }
    $runs = @('run', 'list', '--repo', $Repository, '--workflow', $Workflow, '--event', 'workflow_dispatch', '--branch', 'main',
        '--limit', '20', '--json', 'databaseId,headSha')
    if (-not $build) {
        if (Test-Path -LiteralPath $Dir) { Remove-Item -LiteralPath $Dir -Recurse -Force }
        $null = New-Item -ItemType Directory -Force -Path $Dir
        # The build puts this public key in the agent. Nothing else may be in it.
        $null = Invoke-Tool 'gh' @('variable', 'set', 'RMM_ROOT_PUBKEYS', '--repo', $Repository, '--body', $Root)
        $before = @((Invoke-Tool 'gh' $runs) -join "`n" | ConvertFrom-Json | ForEach-Object { $_ } | ForEach-Object { $_.databaseId })
        $null = Invoke-Tool 'gh' @('workflow', 'run', $Workflow, '--repo', $Repository, '--ref', 'main', '-f', "version=$Version")
        $deadline = (Get-Date).AddMinutes(2)
        do {
            Start-Sleep -Seconds 3
            $new = @((Invoke-Tool 'gh' $runs) -join "`n" | ConvertFrom-Json | ForEach-Object { $_ } | Where-Object { $_.databaseId -notin $before })
        } while ($new.Count -eq 0 -and (Get-Date) -lt $deadline)
        if ($new.Count -ne 1) { throw "Cannot tell which build is yours. Look at https://github.com/$Repository/actions, then start the guide again." }
        $build = [pscustomobject]@{ run = $new[0].databaseId; commit = $new[0].headSha; root = $Root; downloaded = $false }
        Save-Json $mark $build
        if ($build.commit -ne $Commit) {
            throw "GitHub builds commit $($build.commit.Substring(0, 12)), which is newer than the code on this PC. Start the guide again: it gets that code and goes on with this build."
        }
    }
    if (-not $build.downloaded) {
        $url = "https://github.com/$Repository/actions/runs/$($build.run)"
        Say "GitHub builds agent $Version. This takes about half an hour and needs nothing from you: $url"
        try { $null = Invoke-Tool 'gh' @('run', 'watch', "$($build.run)", '--repo', $Repository, '--exit-status', '--interval', '30') }
        catch {
            # Without the mark, the next run starts a new build.
            if (Ask 'The build failed, or the connection did. Start a new build next time?' $true) { Remove-Item -LiteralPath $mark -Force }
            throw "Agent $Version was not built. Look at $url"
        }
        $files = Join-Path $Dir 'download'
        if (Test-Path -LiteralPath $files) { Remove-Item -LiteralPath $files -Recurse -Force }
        $null = Invoke-Tool 'gh' @('run', 'download', "$($build.run)", '--repo', $Repository, '--name', 'agent', '--dir', $files)
        Get-ChildItem -LiteralPath $files -File | Move-Item -Destination $Dir -Force
        $build.downloaded = $true
        Save-Json $mark $build
    }
    $build.commit
}

function Invoke-LocalBuild([string]$Dir, [string]$Version, [string]$Commit, [string]$Root) {
    $mark = Join-Path $Dir 'build.json'
    $done = if (Test-Path -LiteralPath $mark) { Read-Json $mark } else { $null }
    if ($done -and $done.commit -eq $Commit -and $done.root -eq $Root) { return }
    Say "Building agent $Version. This takes a while and needs nothing from you."
    if (Test-Path -LiteralPath $Dir) { Remove-Item -LiteralPath $Dir -Recurse -Force }
    $null = New-Item -ItemType Directory -Force -Path $Dir
    $env:RMM_ROOT_PUBKEYS = $Root
    $env:RMM_AGENT_VERSION = $Version
    Push-Location $Repo
    try {
        $null = Invoke-Tool 'cargo' @('run', '--locked', '-p', 'xtask', '--', 'msi', '--out', $Dir) -Show
        Copy-Item -LiteralPath (Join-Path $Dir 'staging\rmm-agent.exe') -Destination $Dir
        $null = Invoke-Tool 'wix' @('build', 'installer\wix\Package.wxs', '-arch', 'x64', '-ext', 'WixToolset.Util.wixext',
            '-d', 'Version=99.0.0', '-d', "BinDir=$(Join-Path $Dir 'staging')", '-o', (Join-Path $Dir 'upgrade-test.msi'))
    }
    finally { Pop-Location; $env:RMM_ROOT_PUBKEYS = $null; $env:RMM_AGENT_VERSION = $null }
    Save-Json $mark ([pscustomobject]@{ commit = $Commit; root = $Root })
}

# The files to release: rmm-agent.exe, the installer, and the same installer
# with a higher version for the upgrade test. Nothing in them runs before the checks.
function Get-AgentBuild([string]$Version) {
    $dir = if ($BuildDir) { $BuildDir } elseif ($BuildHere) { Join-Path $WorkDir "agent-$Version-local" } else { Join-Path $WorkDir "agent-$Version" }
    $commit = (Invoke-Tool 'git' @('-C', $Repo, 'rev-parse', 'HEAD'))[0]
    $root = Get-Setting 'root_key'
    if ($BuildHere) { Invoke-LocalBuild $dir $Version $commit $root }
    elseif (-not $BuildDir) { $commit = Get-GitHubBuild $dir $Version $commit $root }
    $agent = Join-Path $dir 'rmm-agent.exe'
    $msi = Join-Path $dir "rmm-agent-$Version-x64.msi"
    $test = Join-Path $dir 'upgrade-test.msi'
    foreach ($f in $agent, $msi, $test) { if (-not (Test-Path -LiteralPath $f)) { throw "$f is missing." } }
    $result = [pscustomobject]@{ Agent = $agent; AgentSha = Get-Sha256 $agent; Msi = $msi; MsiSha = Get-Sha256 $msi
        UpgradeMsi = $test; UpgradeSha = Get-Sha256 $test; Commit = $commit }
    if (-not $BuildHere) {
        foreach ($f in $agent, $msi, $test) {
            try {
                $null = Invoke-Tool 'gh' @('attestation', 'verify', $f, '--repo', $Repository, '--signer-workflow', "$Repository/.github/workflows/$Workflow",
                    '--source-ref', 'refs/heads/main', '--source-digest', $commit, '--deny-self-hosted-runners')
            }
            catch { throw "GitHub did not vouch that $(Split-Path -Leaf $f) was built from commit $($commit.Substring(0, 12)) of main. Do not release it. $_" }
        }
        Good "GitHub built the files from commit $($commit.Substring(0, 12)) of main"
    }
    $bytes = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($agent))
    # An agent never needs code that can sign.
    if ($bytes.Contains('RMM_TRUST_SIGN_MODULE_PRESENT')) { throw 'This agent contains signing code. Do not release it.' }
    if (-not $bytes.Contains($root)) { throw 'This agent does not have your root public key in it, so it would reject everything. Do not release it.' }
    if ($bytes -match "[0-9a-f]{64},$root|$root,[0-9a-f]{64}") { throw 'This agent trusts another root key besides yours. Do not release it.' }
    $says = (Invoke-Tool $agent @('--version'))[0]
    if ($says -ne "rmm-agent $Version") { throw "The agent says '$says', not version $Version." }
    Good "Agent $Version is checked"
    $result
}

function Get-GitHubUser { (Invoke-Tool 'gh' @('api', 'user', '--hostname', 'github.com', '--jq', '.login'))[0] }

# Signs in to GitHub when needed. It shows a code to type in the browser.
function Connect-GitHub {
    try { $null = Get-GitHubUser; return } catch { }
    Say 'Sign in to GitHub, with the account that owns the RMM repository. The guide signs out again after the build.'
    # With SSH and no key, gh does not offer to give git this sign-in, which would also ask for more rights.
    & gh auth login --hostname github.com --git-protocol ssh --skip-ssh-key --web
    if ($LASTEXITCODE -ne 0) { throw 'Not signed in to GitHub.' }
    try { Set-Setting 'github_signin' (Get-GitHubUser) }
    catch { throw "GitHub did not say who signed in. Sign out with: gh auth logout. $_" }
}

# Signs out, but only when the guide signed in, now or before its window was closed.
function Disconnect-GitHub {
    $user = Get-Setting 'github_signin'
    if (-not $user) { return }
    try {
        $null = Invoke-Tool 'gh' @('auth', 'logout', '--hostname', 'github.com', '--user', $user)
        Set-Setting 'github_signin' $null
        Good 'Signed out of GitHub'
    }
    catch { Warn "Still signed in to GitHub as $user. Sign out with: gh auth logout" }
}

# Stops when a file changed after the checks.
function Assert-Checked([string]$Path, [string]$Sha) {
    if ((Get-Sha256 $Path) -ne $Sha) { throw "$Path is not the file that was checked. Do not use it. Find out what changed it." }
}

function Test-InstallerChanged([string]$Commit) {
    $last = Get-Setting 'installer_checked'
    if (-not $last) { return $true }
    try {
        $changed = Invoke-Tool 'git' @('-C', $Repo, 'diff', '--name-only', $last, $Commit, '--',
            'installer', 'crates/rmm-datadir', 'crates/rmm-watchdog', 'crates/rmm-session', 'xtask/src/msi.rs')
        $changed.Count -gt 0
    }
    catch { $true }
}

function Step-InstallerCheck($Build) {
    if (-not (Test-InstallerChanged $Build.Commit)) { Good 'The installer is the same as when you last checked it'; return }
    Title 'Installer on Windows 10 and 11'
    Say 'Tests in GitHub only cover Windows Server, so try the installer on one throwaway VM of each. A script does the work.'
    Open-Page "$($script:Psa)/rmm/enrollment"
    Say 'Make an enrollment token there for a test client: 2 uses, valid for 1 day.'
    while ($true) {
        $token = (New-Object Net.NetworkCredential('', (Read-Host 'Paste the token' -AsSecureString))).Password
        if ($token -like 'rmmenr_*') { break }
    }
    $kit = Join-Path $WorkDir 'installer-check'
    if (Test-Path -LiteralPath $kit) { Remove-Item -LiteralPath $kit -Recurse -Force }
    $null = New-Item -ItemType Directory -Path $kit
    try {
        Copy-Item -LiteralPath $Build.Msi -Destination (Join-Path $kit 'rmm-agent.msi')
        Copy-Item -LiteralPath $Build.UpgradeMsi -Destination (Join-Path $kit 'upgrade-test.msi')
        Assert-Checked (Join-Path $kit 'rmm-agent.msi') $Build.MsiSha
        Assert-Checked (Join-Path $kit 'upgrade-test.msi') $Build.UpgradeSha
        foreach ($f in 'installer-check.ps1', 'msi-check.ps1') { Copy-Item -LiteralPath (Join-Path $PSScriptRoot $f) -Destination $kit }
        Save-Text (Join-Path $kit 'CHECK.cmd') ("@echo off`r`npowershell.exe -NoProfile -Command `"Start-Process powershell.exe -Verb RunAs -ArgumentList " +
            "'-NoProfile -ExecutionPolicy Bypass -NoExit -File \`"%~dp0installer-check.ps1\`"'`"`r`n")
        Save-Json (Join-Path $kit 'check.json') ([pscustomobject]@{ server = $script:Server; token = $token })
        $since = [DateTimeOffset]::UtcNow
        if ($Desktop) { Start-Process explorer.exe $kit }
        Say "Copy the folder $kit into each VM and double-click CHECK.cmd there. It takes about 15 minutes."
        Wait-Enter 'Wait until both VMs say ALL CHECKS PASSED'
        $seen = @((Get-Api '/api/v1/admin/agents?limit=500').agents | Where-Object {
                $_.last_seen -and [DateTimeOffset]$_.last_seen -gt $since -and $_.version_reported_at -and [DateTimeOffset]$_.version_reported_at -gt $since })
        foreach ($a in $seen) { Say "  The server saw $($a.hostname), agent $($a.version)" }
        $twice = @($seen | Group-Object hostname | Where-Object { $_.Count -gt 1 })
        if ($twice.Count -gt 0) { Warn "Listed more than once: $(($twice | ForEach-Object { $_.Name }) -join ', '). An upgrade must keep the same device." }
        if ($seen.Count -lt 2) { Warn "The server saw $($seen.Count) new device(s), not 2." }
        if (-not (Ask 'Did both VMs say ALL CHECKS PASSED, and are both listed here once?' $false)) { throw 'Do not release. Send the text from the VM window to whoever maintains the agent.' }
    }
    finally { Remove-Item -LiteralPath $kit -Recurse -Force -ErrorAction SilentlyContinue }
    Set-Setting 'installer_checked' $Build.Commit
    Good 'The installer works on Windows 10 and 11'
}

function Get-ReleaseVersion {
    $latest = (Get-Api '/api/v1/admin/rollout').latest_release
    $script:LatestSeq = if ($latest) { [long]$latest.seq } else { 0 }
    $current = if ($latest) { [version]$latest.version } else { [version]'0.0.0' }
    $wanted = $AgentVersion
    if (-not $wanted) {
        $wanted = Get-Setting 'releasing'
        if ($wanted -and -not (Ask "Go on with agent ${wanted}?" $true)) { $wanted = $null }
    }
    if (-not $wanted) {
        $next = if ($current -lt [version]$FirstVersion) { $FirstVersion } else { "$($current.Major).$($current.Minor + 1).0" }
        if ($latest) { Say "Agents now get version $current." }
        if (-not (Ask 'Release a new agent too?' ($current -lt [version]$FirstVersion))) { return $null }
        $a = (Read-Host "Version [$next]").Trim()
        $wanted = if ($a) { $a } else { $next }
    }
    if ($wanted -notmatch '^\d+\.\d+\.\d+$') { throw "$wanted is not a version like $FirstVersion." }
    if ([version]$wanted -lt [version]$FirstVersion) { throw "The first version of this agent is $FirstVersion." }
    if ([version]$wanted -eq $current) { Set-Setting 'releasing' $null; Good "Agent $wanted is already published"; return $null }
    if ([version]$wanted -lt $current) { throw "Agents do not go back from $current to $wanted. Use a higher version." }
    # Agents refuse a lower number than they had, so a much higher one cannot be taken back.
    $seen = [long]"0$(Get-Setting 'seen_release')"
    if ($script:LatestSeq -gt $seen + 100 -and -not (Ask "The server says that the last release has number $($script:LatestSeq). This PC knows $seen. Go on from the server's number?" $false)) {
        throw 'The release number on the server is not what you expect. Nothing was signed.'
    }
    $script:LatestSeq = [Math]::Max($script:LatestSeq, $seen)
    Set-Setting 'releasing' $wanted
    $wanted
}

# ---------------------------------------------------------------- step: sign and publish

function New-Document([string]$Kind, [string]$Name, [string]$Draft, [string]$Backend, [string]$Role, [string]$About) {
    [pscustomobject]@{ Kind = $Kind; Name = $Name; Draft = $Draft; Backend = $Backend; Role = $Role; About = $About
        Out = (Join-Path $WorkDir "$Name.env") }
}

# What a technician entry allows, one line for each thing that can change.
function Get-TechLines($Tech) {
    foreach ($c in @($Tech.client_scope)) { if ($c -eq '*') { 'all clients' } else { "client $c" } }
    foreach ($p in @($Tech.perms)) { "permission $p" }
    foreach ($k in @($Tech.creds)) {
        $sum = [Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes((Get-Canonical $k)))
        "hardware key $("$($k.cred_id)".Substring(0, [Math]::Min(16, "$($k.cred_id)".Length))), fingerprint $([BitConverter]::ToString($sum).Replace('-', '').Substring(0, 16).ToLower())"
    }
}

# Every difference between two technician lists. The old one was checked: it is
# what the signer agreed to before.
function Compare-Techs([object[]]$Old, [object[]]$New) {
    foreach ($t in $New) {
        $was = @($Old | Where-Object { $_.tech_id -ceq $t.tech_id })
        $lines = @(Get-TechLines $t)
        if ($was.Count -eq 0) {
            "+ NEW: $($t.tech_id)"
            $lines | ForEach-Object { "    + $_" }
        }
        elseif ((Get-Canonical $was[0]) -cne (Get-Canonical $t)) {
            "! CHANGED: $($t.tech_id)"
            $before = @(Get-TechLines $was[0])
            $lines | Where-Object { $_ -cnotin $before } | ForEach-Object { "    + $_" }
            $before | Where-Object { $_ -cnotin $lines } | ForEach-Object { "    - $_" }
        }
    }
    foreach ($t in $Old) { if ($t.tech_id -cnotin @($New | ForEach-Object { $_.tech_id })) { "- REMOVED: $($t.tech_id)" } }
}

function Step-Sign($Build, [string]$Version) {
    $now = Get-Now
    $documents = @()

    # Agents install nothing without a valid list of revoked files.
    $list = Get-Trust 'revocations'
    if (-not $list -or $list.expires_at -lt $now + 30 * $Day) {
        $hashes = @(if ($list) { $list.revoked_hashes })
        $draft = Join-Path $WorkDir 'revocations.json'
        Save-Json $draft ([pscustomobject]@{
                seq = $(if ($list) { $list.seq + 1 } else { 1 }); issued_at = $now - 60; expires_at = $now + 59 * $Day; revoked_hashes = $hashes })
        $documents += New-Document 'revocations' 'revocations' $draft $CatalogKey 'artifact-revoke' "The list of blocked files, $(if ($list) { 'unchanged' } else { 'the first one' }) ($($hashes.Count) in it), valid for 59 more days."
    }

    # Who may open a shell or run a script. The server drafts it from the registered hardware keys.
    $list = Get-Trust 'techlist'
    # Only its technicians are used. The number and the dates are set here.
    $techs = @((Get-Api '/api/v1/admin/techlist-draft').techs)
    foreach ($t in $techs) {
        foreach ($text in @($t.tech_id) + @($t.client_scope) + @($t.perms) + @($t.creds | ForEach-Object { $_.cred_id })) {
            if ("$text" -cnotmatch '\A[\x21-\x7e]+\z') { throw "The server's draft of the technician list has a name with odd characters in it. Nothing was signed. Find out where it comes from." }
        }
    }
    $draft = Join-Path $WorkDir 'techlist.json'
    Save-Json $draft ([pscustomobject]@{
            seq = $(if ($list) { $list.seq + 1 } else { 1 }); issued_at = $now - 60; expires_at = $now + 30 * $Day; techs = $techs })
    $before = @(if ($list) { $list.techs })
    if ($techs.Count -eq 0 -and $before.Count -eq 0) { Warn 'No technician has registered a hardware key yet, so nobody can run scripts. Register one in the PSA (Profile > Hardware keys), then start this guide again.' }
    else {
        $changes = @(Compare-Techs $before $techs)
        if ($changes.Count -gt 0) {
            Title 'Who may open a shell or run a script'
            Say 'The server asks you to sign these changes since the last signed list:'
            foreach ($c in $changes) { Say "  $c" $(if ($c -match '^\S ') { 'Yellow' } else { 'Gray' }) }
            if (-not (Ask 'Do you know who made each of these changes, and are they right?' $false)) { throw 'Nothing was signed. Find out where the change comes from: this list decides who can control every PC.' }
        }
        if ($changes.Count -gt 0 -or -not $list -or $list.expires_at -lt $now + 10 * $Day -or $list.expires_at -gt $now + 31 * $Day) {
            $about = "Who may open a shell or run a script, valid for 30 days: $($techs.Count) technician(s), $(if ($changes.Count -gt 0) { 'with the changes above' } else { 'no changes' })."
            $documents += New-Document 'techlist' 'techlist' $draft $CatalogKey 'techlist' $about
        }
    }

    if ($Build) {
        $draft = Join-Path $WorkDir "release-$Version.json"
        Assert-Checked $Build.Agent $Build.AgentSha
        $hash = $Build.AgentSha
        Save-Json $draft ([pscustomobject]@{
                seq = $script:LatestSeq + 1; version = $Version; issued_at = $now - 60; expires_at = $now + 365 * $Day
                artifacts = @([pscustomobject]@{ platform = 'windows-x86_64'; sha256 = $hash; size = (Get-Item -LiteralPath $Build.Agent).Length; name = 'rmm-agent.exe' }) })
        $documents += New-Document 'release' "release-$Version" $draft $ReleaseKey 'release' "Agent $Version, release number $($script:LatestSeq + 1), built from commit $($Build.Commit.Substring(0, 12)), SHA-256 $($hash.Substring(0, 16))..."
    }
    foreach ($d in $script:Chosen) {
        $about = if ($d.About) { $d.About } else { $Optional[$d.Id] }
        $documents += New-Document 'definition' $d.Id $d.File $CatalogKey 'catalog' "Version $($d.Version). $($d.Title)`n      $about"
    }
    if ($documents.Count -eq 0) { return }

    Title 'Your signature'
    foreach ($d in $documents) { Say ''; Say "  $($d.Name)" 'White'; Say "      $($d.About)" }
    if (@($script:Chosen | Where-Object { $_.Capability -eq $ScriptCapability }).Count -gt 0) {
        Say ''
        if ($Desktop -and (Ask 'Open the folder with the scripts, to read them first?' $false)) { Start-Process explorer.exe (Join-Path $Repo 'catalog\scripts') }
    }
    Say ''
    Say "To sign: $($documents.Count). You enter the PIN once and touch the YubiKey once for each."
    if ((Read-Host 'Type yes to sign all of these') -cne 'yes') { throw 'Nothing was signed.' }
    $ids = @{}
    foreach ($d in $documents) { $ids["$($d.Backend) $($d.Role)"] = Get-SigningKey $d.Backend $d.Role }
    $ownPin = $false
    try {
        if ('card' -in @($documents | ForEach-Object { $_.Backend }) -and -not $env:RMM_CARD_PIN) {
            $env:RMM_CARD_PIN = (New-Object Net.NetworkCredential('', (Read-Host 'PIN of the YubiKey' -AsSecureString))).Password
            $ownPin = $true
        }
        $n = 0
        foreach ($d in $documents) {
            $n++
            Say "  $n of $($documents.Count): touch the YubiKey for $($d.Name)" 'White'
            # Stops at the first failure: a wrong PIN three times blocks the key.
            $null = Invoke-Tool $script:Sign @('sign', '--type', $d.Kind, '--in', $d.Draft, '--backend', $d.Backend,
                '--expect-key-id', $ids["$($d.Backend) $($d.Role)"], '--out', $d.Out, '--yes', '--force')
        }
    }
    finally { if ($ownPin) { $env:RMM_CARD_PIN = $null } }
    foreach ($d in $documents) { Confirm-Signature $d.Out (Join-Path $WorkDir 'manifest-current.env') }
    Good "Signed and checked: $($documents.Count)"

    Title 'Publish'
    foreach ($d in $documents | Where-Object { $_.Kind -in 'revocations', 'techlist' }) { Publish-Trust $d.Kind $d.Out }
    $release = @($documents | Where-Object { $_.Kind -eq 'release' })
    if ($release.Count -gt 0) {
        $up = (Invoke-Api 'POST' '/api/v1/admin/artifacts' -File $Build.Agent -Expect 200, 201).Text | ConvertFrom-Json
        if ($up.sha256_hex -ne $Build.AgentSha) { throw 'The server stored another file than the one you signed.' }
        Good 'Uploaded the agent'
        $rollout = Get-Api '/api/v1/admin/rollout'
        # A newer server offers it to a few PCs first.
        $when = if ($rollout.PSObject.Properties['stage']) { 'in stages, a few PCs first' } else { 'within about 15 minutes' }
        Say "$($rollout.total_active) active PC(s) install agent $Version after this, $when. They do not go back to an older version." 'Yellow'
        if ((Read-Host 'Type publish to go on') -cne 'publish') { throw 'The agent was not published. Start the guide again when you are ready.' }
        Publish-Trust 'release' $release[0].Out
        if ((Get-Api '/api/v1/admin/rollout').latest_release.version -ne $Version) { throw "The server does not offer agent $Version yet." }
        Set-Setting 'releasing' $null
        Set-Setting 'seen_release' ($script:LatestSeq + 1)
        Note "Install this on PCs that already have the agent: $($Build.Msi)"
    }
    foreach ($d in $documents | Where-Object { $_.Kind -eq 'definition' }) {
        $null = Invoke-Api 'PUT' '/api/v1/catalog' -File $d.Out -Expect 200, 201, 204
        Good "Published $($d.Name)"
    }
}

# ---------------------------------------------------------------- step: test PC

# What to run on the test PC: a look first where the fix has one, then for real.
$Tests = @(
    @{ Id = 'service.restart'; Real = @{ service = 'Spooler' } }
    @{ Id = 'network.refresh'; Real = @{ renew_ip = $false } }
    @{ Id = 'device.policy-sync'; Real = @{}; Check = 'If this PC is in Intune: did its last check-in time in Intune change? If it is in a domain: did a changed computer policy arrive?' }
    @{ Id = 'apps.close-hung'; Look = @{ mode = 'show only'; app = 'msedge' }; Real = @{ mode = 'close'; app = 'msedge' }
        Before = 'Sign in on the test PC and open Edge and one other app'; Check = 'Did Edge close completely, and nothing else?' }
    @{ Id = 'windows-update.reset'; Look = @{ mode = 'show only' }; Real = @{ mode = 'reset' }; Check = 'Does "Check for updates" in Settings on the test PC still work?' }
    @{ Id = 'maintenance.disk-cleanup'; Look = @{ mode = 'show only'; older_than_days = 30 }; Real = @{ mode = 'delete'; older_than_days = 30 }
        Check = 'Are documents and downloads still there, and are the browsers still signed in with their saved passwords?' }
    @{ Id = 'maintenance.recycle-bin'; Look = @{ mode = 'show only'; deleted_days_ago = 30 }; Real = @{ mode = 'delete'; deleted_days_ago = 30 }
        Check = 'Are newer items still in the recycle bin?' }
)

function Invoke-Fix([string]$AgentId, [string]$ContentId, [hashtable]$Params) {
    $r = Invoke-Api 'POST' "/api/v1/agents/$AgentId/actions" -Json @{ definition_content_id = $ContentId; params = $Params }
    if ($r.Status -eq 403) {
        Warn 'You may not run this one. A script fix needs a hardware key of yours, registered in the PSA, and your name in the signed list. Start the guide again after you register it.'
        return $false
    }
    if ($r.Status -ne 202) { Warn "The server refused it ($($r.Status)): $($r.Text)"; return $false }
    $id = ($r.Text | ConvertFrom-Json).cmd_id
    $deadline = (Get-Date).AddMinutes(16)
    do {
        Start-Sleep -Seconds 3
        $run = Get-Api "/api/v1/action-runs/$id"
    } while ($run.status -eq 'queued' -and (Get-Date) -lt $deadline)
    foreach ($s in @($run.stages)) { if ($s -and $s.PSObject.Properties['detail'] -and $s.detail -notin 'no steps', 'nothing captured') { Say "      $($s.detail.Replace("`n", "`n      "))" } }
    if ($run.status -ne 'succeeded') { Warn "It ended as $($run.status). $($run.reason)" }
    $run.status -eq 'succeeded'
}

function Step-TestPc {
    Title 'Test PC'
    Say 'Try every fix on one PC that has been used for a while, before any client gets one.'
    if (-not (Ask 'Do that now? You can also start the guide again later for this.' $true)) { Warn 'The fixes were not tried on a test PC yet.'; return }
    $name = (Read-Host 'Name of the test PC').Trim()
    while ($true) {
        $found = @((Get-Api '/api/v1/admin/agents?status=active&limit=500').agents | Where-Object { $_.hostname -eq $name })
        if ($found.Count -eq 1 -and $found[0].version -match '^\d+\.\d+\.\d+$' -and [version]$found[0].version -ge [version]$FirstVersion) { break }
        if ($found.Count -eq 0) { Say "No active device is called $name." }
        elseif ($found.Count -gt 1) { Say "$($found.Count) devices are called $name." }
        else { Say "$name still has agent $($found[0].version). Install the new MSI on it now; waiting for the update can take days." }
        $again = (Read-Host 'Press Enter to look again, or type another name (stop to skip this)').Trim()
        if ($again -eq 'stop') { Warn 'The fixes were not tried on a test PC yet.'; return }
        if ($again) { $name = $again }
    }
    $agent = $found[0].agent_id
    $catalog = @((Get-Api '/api/v1/catalog') | ForEach-Object { $_ })
    foreach ($t in $Tests) {
        $item = @($catalog | Where-Object { $_.id -eq $t.Id } | Sort-Object { [int]$_.version } -Descending)
        if ($item.Count -eq 0) { continue }
        Say ''; Say "  $($t.Id): $($item[0].title)" 'White'
        if (-not (Ask "Try it on ${name}?" $true)) { Warn "$($t.Id) was not tried"; continue }
        if ($t.ContainsKey('Before')) { Wait-Enter $t.Before }
        if ($t.ContainsKey('Look')) {
            Say '    What it would do:'
            if (-not (Invoke-Fix $agent $item[0].content_id $t.Look)) { continue }
            if (-not (Ask 'Does that look right? Then it runs for real.' $false)) { Warn "$($t.Id) was only looked at"; continue }
        }
        if (-not (Invoke-Fix $agent $item[0].content_id $t.Real)) { Warn "$($t.Id) did not work on $name"; continue }
        if ($t.ContainsKey('Check') -and -not (Ask $t.Check $false)) { Warn "$($t.Id): not confirmed: $($t.Check)"; continue }
        Good "$($t.Id) works on $name"
    }
    if (Ask 'Did the PSA refuse a manager who tried to run a script fix? (Sign in as one and try network.refresh)' $false) { Good 'A manager cannot run a script fix' }
    else { Warn 'Not checked: a manager cannot run a script fix' }
}

# ---------------------------------------------------------------- run

$null = New-Item -ItemType Directory -Force -Path $WorkDir
$WorkDir = (Resolve-Path -LiteralPath $WorkDir).Path
$script:Settings = if (Test-Path -LiteralPath $SettingsFile) { Read-Json $SettingsFile } else { [pscustomobject]@{} }
$script:Manifest = $null
$script:IsNew = $false
$script:Chosen = @()
$script:LatestSeq = 0
Say 'RMM release guide' 'White'
Say "Close it at any time and start it again: it picks up where it stopped. Notes go to $Report."
try {
    Title 'This PC'
    Install-Tools
    Confirm-Checkout
    Say 'Building the signing tool.'
    $null = Invoke-Tool 'cargo' @('build', '--release', '--locked', '--manifest-path', (Join-Path $Repo 'Cargo.toml'), '-p', 'rmm-sign')
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $Repo 'target' }
    $script:Sign = Join-Path $target "release/rmm-sign$Exe"
    # The definitions hold exactly the scripts in catalog/scripts.
    Push-Location $Repo
    try { $null = Invoke-Tool 'cargo' @('run', '--quiet', '--locked', '-p', 'xtask', '--', 'catalog', '--check') } finally { Pop-Location }
    Good 'The tools and the checkout are ready'

    Read-Definitions
    Step-Servers
    Step-Choose
    Step-Manifest
    Step-Webhook
    Title 'Agent'
    $version = Get-ReleaseVersion
    $build = $null
    if ($version) {
        try {
            if (-not $BuildHere) { Connect-GitHub }
            $build = Get-AgentBuild $version
        }
        finally { Disconnect-GitHub }
        Step-InstallerCheck $build
    }
    Step-Sign $build $version
    if ($version) {
        Assert-Checked $build.Msi $build.MsiSha
        Say ''
        Say 'PCs that already have the agent update themselves, but the installer has fixes that only a new installation brings.' 'White'
        Say "Install this on them, as you install any other program: $($build.Msi)"
    }
    Step-TestPc
    if (Test-Chosen 'patching.install') { Say ''; Say 'Before the first patching schedule: try patching on the test PC with the list in docs\patching.md.' 'White' }
    Title 'Done'
    $open = @(Select-String -LiteralPath $Report -Pattern '  NOTE  ' -ErrorAction SilentlyContinue)
    if ($open.Count -gt 0) { Say "Still open or worth a look: see the lines with NOTE in $Report" 'Yellow' }
}
catch {
    Note "STOP  $($_.Exception.Message)"
    Write-Host ''
    Write-Host "Stopped: $($_.Exception.Message)" -ForegroundColor Red
    if ($Rehearsal) { Write-Host $_.ScriptStackTrace }
    exit 1
}
