<#
.SYNOPSIS
  Signs a trust manifest with the root key, on a Windows computer without a network.

.DESCRIPTION
  release-guide.ps1 puts this file on a USB stick, next to rmm-sign.exe and the
  manifest to sign. Double-click SIGN.cmd there. It asks for the passphrase,
  shows what changes, and signs after you type yes.

  A first manifest has no root key yet: then it makes one and two copies of it.
  Only the signed manifest and the public key go back on the USB stick.
#>
param(
    # Where root.age is. Searched for on every drive when left out.
    [string]$KeyFile,
    # First manifest only: the two folders for the key and its copy.
    [string]$NewKeyFolder,
    [string]$CopyFolder,
    # Only for a test with throwaway keys: allows a network and does not ask for the yes.
    [switch]$TestWithNetwork
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$onWindows = $env:OS -eq 'Windows_NT'
$sign = Join-Path $here $(if ($onWindows) { 'rmm-sign.exe' } else { 'rmm-sign' })
$draft = Join-Path $here 'manifest.json'
$current = Join-Path $here 'manifest-current.env'
$out = Join-Path $here 'manifest.env'
$first = -not (Test-Path -LiteralPath $current)

function Read-Secret([string]$Prompt) {
    $s = Read-Host $Prompt -AsSecureString
    (New-Object Net.NetworkCredential('', $s)).Password
}

function Get-PublicKey([string]$Path) {
    $text = & $sign pubkey --backend "file:$Path"
    if ($LASTEXITCODE -ne 0) { throw "Cannot open $Path. Is the passphrase right?" }
    $line = $text | Where-Object { $_ -match '^public_key: ([0-9a-f]{64})$' }
    if (-not $line) { throw 'rmm-sign printed no public key.' }
    ($line -split ' ')[1]
}

foreach ($f in $sign, $draft) {
    if (-not (Test-Path -LiteralPath $f)) { throw "$f is missing. Prepare the USB stick again." }
}
Write-Host "rmm-sign fingerprint: $((Get-FileHash -LiteralPath $sign -Algorithm SHA256).Hash.Substring(0, 16).ToLower())"
Write-Host 'Compare it with the one that the other computer shows.'

while (-not $TestWithNetwork) {
    $up = @([Net.NetworkInformation.NetworkInterface]::GetAllNetworkInterfaces() |
        Where-Object { $_.OperationalStatus -eq 'Up' -and $_.NetworkInterfaceType -ne 'Loopback' })
    if ($up.Count -eq 0) { break }
    Write-Host "This computer still has a network: $(($up | ForEach-Object { $_.Name }) -join ', ')" -ForegroundColor Yellow
    $null = Read-Host 'Turn on airplane mode and unplug the cable, then press Enter'
}

try {
    if ($first) {
        Write-Host 'There is no manifest yet, so this makes a new root key.'
        if (-not $NewKeyFolder) { $NewKeyFolder = Read-Host 'Folder or drive for the root key (a new USB stick, for example E:\)' }
        if (-not $CopyFolder) { $CopyFolder = Read-Host 'Folder or drive for its copy (another new USB stick)' }
        foreach ($d in $NewKeyFolder, $CopyFolder) {
            if (-not (Test-Path -LiteralPath $d)) { throw "$d does not exist." }
            if ((Resolve-Path -LiteralPath $d).Path.StartsWith($here, 'OrdinalIgnoreCase')) { throw 'Not on this stick: it goes back to a computer with a network.' }
        }
        if ((Resolve-Path $NewKeyFolder).Path -eq (Resolve-Path $CopyFolder).Path) { throw 'The copy needs another place.' }
        $KeyFile = Join-Path $NewKeyFolder 'root.age'
        $copy = Join-Path $CopyFolder 'root.age'
        if (Test-Path -LiteralPath $copy) { throw "$copy already exists." }
        if (-not $env:RMM_SIGN_PASSPHRASE) {
            Write-Host 'Choose a passphrase of at least six random words. Without it the key is useless.'
            $a = Read-Secret 'Passphrase'
            if ($a.Length -lt 20) { throw 'That passphrase is too short.' }
            if ($a -cne (Read-Secret 'The same again')) { throw 'The two are different.' }
            $env:RMM_SIGN_PASSPHRASE = $a
        }
        & $sign keygen-root --out $KeyFile | Out-Null
        if ($LASTEXITCODE -ne 0) { throw 'The root key was not made.' }
        Copy-Item -LiteralPath $KeyFile -Destination $copy
        $root = Get-PublicKey $KeyFile
        if ((Get-PublicKey $copy) -ne $root) { throw 'The copy of the root key does not work.' }
        $json = [IO.File]::ReadAllText($draft).Replace('ROOT_PUBLIC_KEY', $root)
        [IO.File]::WriteAllText($draft, $json)
    }
    else {
        if (-not $KeyFile) {
            $found = @(Get-PSDrive -PSProvider FileSystem | ForEach-Object {
                    Get-ChildItem -LiteralPath $_.Root -Filter 'root.age' -File -Recurse -Depth 2 -ErrorAction SilentlyContinue })
            if ($found.Count -gt 0) { $KeyFile = $found[0].FullName }
            else { $KeyFile = Read-Host 'Put in the USB stick with the root key. Where is root.age' }
        }
        Write-Host "Root key: $KeyFile"
        if (-not $env:RMM_SIGN_PASSPHRASE) { $env:RMM_SIGN_PASSPHRASE = Read-Secret 'Passphrase of the root key' }
        $root = Get-PublicKey $KeyFile
        # The server is not trusted here: the manifest it gave must be signed by this key.
        # As of the day it was signed, because it may have expired.
        $when = (& $sign inspect $current | Select-String '"issued_at": (\d+)').Matches[0].Groups[1].Value
        & $sign verify --roots $root --root-threshold 1 --now $when $current | Out-Null
        if ($LASTEXITCODE -ne 0) { throw 'The current manifest was not signed with this root key. Do not sign. Find out why first.' }
    }

    Write-Host 'Below, lines with - go away and lines with + are new. Read them before you type yes.'
    $arguments = @('sign', '--type', 'manifest', '--in', $draft, '--backend', "file:$KeyFile", '--out', $out, '--force')
    if (-not $first) { $arguments += '--prev', $current }
    if ($TestWithNetwork) { $arguments += '--yes' }
    & $sign @arguments
    if ($LASTEXITCODE -ne 0) { throw 'Nothing was signed.' }
    & $sign verify --roots $root --root-threshold 1 $out | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'The new manifest does not verify.' }
    [IO.File]::WriteAllText((Join-Path $here 'root.pub'), $root)
}
finally {
    $env:RMM_SIGN_PASSPHRASE = $null
}
Write-Host ''
Write-Host 'Done. Take this USB stick back to the other computer.' -ForegroundColor Green
if ($first) {
    Write-Host 'Keep the root key in a safe, its copy in another building, and the passphrase apart from both.'
}
