$ErrorActionPreference = 'Stop'
# Clears the DNS cache. With renew_ip it also asks the DHCP server to renew the
# address of every connected adapter that uses DHCP. It never releases an
# address first, so a failed renewal leaves the current one in place.
ipconfig.exe /flushdns
if ($LASTEXITCODE -ne 0) {
    Write-Output 'The DNS cache could not be cleared.'
    exit 1
}
if ($env:RMM_PARAM_RENEW_IP -ne 'true') { exit 0 }

$filter = 'IPEnabled = TRUE AND DHCPEnabled = TRUE'
$adapters = @(Get-CimInstance Win32_NetworkAdapterConfiguration -Filter $filter)
if ($adapters.Count -eq 0) {
    Write-Output 'No connected adapter gets its address from DHCP, so there was nothing to renew.'
    exit 0
}
$failed = 0
foreach ($a in $adapters) {
    $code = (Invoke-CimMethod -InputObject $a -MethodName RenewDHCPLease).ReturnValue
    if ($code -in 0, 1) {
        Write-Output "$($a.Description): renewed"
    } else {
        Write-Output "$($a.Description): not renewed (code $code), it keeps its address"
        $failed++
    }
}
Get-CimInstance Win32_NetworkAdapterConfiguration -Filter $filter |
    ForEach-Object { Write-Output "$($_.Description): $($_.IPAddress -join ', ')" }
if ($failed -gt 0) { exit 1 }
