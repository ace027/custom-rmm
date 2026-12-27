#!/bin/bash
# Creates one Azure server and starts the installer on it. COSTS MONEY every month; it shows the
# price and asks first. Run it in Azure Cloud Shell (https://shell.azure.com, Bash), as Owner of the
# subscription. Details: docs/runbooks/deployment.md.
#   curl -fsSLO https://github.com/ace027/custom-rmm/releases/latest/download/azure-setup.sh
#   bash azure-setup.sh create rmm|psa    create the server and install the app
#   bash azure-setup.sh ssh rmm|psa       open SSH for this session only, and connect
# Optional: LOCATION (default westus3), SIZE, DISK_GB (default 64).
set -euo pipefail

die() { echo "azure-setup.sh: $*" >&2; exit 1; }
step() { echo "==> $*"; }
[[ $# -eq 2 && $1 =~ ^(create|ssh)$ && $2 =~ ^(rmm|psa)$ ]] || die "use: azure-setup.sh create|ssh rmm|psa"
command=$1 app=$2
location=${LOCATION:-westus3}
disk_gb=${DISK_GB:-64}
# The PSA's malware scanner needs the memory.
if [[ $app == psa ]]; then size=${SIZE:-Standard_B2as_v2}; else size=${SIZE:-Standard_B2als_v2}; fi
group=msp-$app
vm=$app-server
user=mspadmin
[[ $location =~ ^[a-z0-9]+$ && $size =~ ^[A-Za-z0-9_]+$ && $disk_gb =~ ^[0-9]+$ ]] || die "LOCATION, SIZE or DISK_GB is not valid"
az account show -o none 2>/dev/null || die "sign in first: az login"

close_ssh() { az network nsg rule delete -g "$group" --nsg-name "$vm-nsg" -n ssh -o none 2>/dev/null || true; }
connect() { # command to run there, or nothing for a shell
  local mine ip
  mine=$(curl -fsS --proto '=https' https://api.ipify.org) || die "could not find this session's address"
  [[ $mine =~ ^[0-9.]+$ ]] || die "could not find this session's address"
  trap close_ssh EXIT
  step "opening SSH for $mine only, until you disconnect"
  az network nsg rule create -g "$group" --nsg-name "$vm-nsg" -n ssh --priority 100 --access Allow --protocol Tcp \
    --direction Inbound --source-address-prefixes "$mine/32" --destination-port-ranges 22 -o none
  ip=$(az vm show -d -g "$group" -n "$vm" --query publicIps -o tsv)
  for _ in $(seq 1 30); do
    ssh -o StrictHostKeyChecking=accept-new -o ConnectTimeout=5 "$user@$ip" true 2>/dev/null && break
    sleep 5
  done
  ssh -t -o StrictHostKeyChecking=accept-new -o ServerAliveInterval=30 "$user@$ip" "$@"
}

if [[ $command == ssh ]]; then connect; exit; fi

if az vm show -g "$group" -n "$vm" -o none 2>/dev/null; then
  die "$vm exists already. To finish its setup: bash azure-setup.sh ssh $app, then: sudo mspctl setup $app"
fi
price=$(curl -fsSG https://prices.azure.com/api/retail/prices --data-urlencode \
  "\$filter=armRegionName eq '$location' and armSkuName eq '$size' and priceType eq 'Consumption'" \
  | python3 -I -c '
import json, sys
hours = [i["retailPrice"] for i in json.load(sys.stdin)["Items"]
         if "Windows" not in i["productName"] and not {"Spot", "Low"} & set(i["skuName"].split())]
print(f"{min(hours) * 730:.0f}" if hours else "?")') || price="?"
cat <<TEXT

This creates in $location, in the resource group $group:
  - an Ubuntu 24.04 server, $size: about \$$price a month at list price
  - its $disk_gb GB disk, a public address and a storage account for backups: extra, usually less than the server
Subscription: $(az account show --query name -o tsv)
Check the total at https://azure.microsoft.com/pricing/calculator before you go on.

TEXT
read -r -p "Azure will bill you for this every month. Type create to go on: " answer
[[ $answer == create ]] || die "stopped; nothing was created"

step "network"
az group create -n "$group" -l "$location" -o none
az network nsg create -g "$group" -n "$vm-nsg" -o none
read -r -p "How will people reach it? tunnel (Cloudflare, no open ports) or ports: " access
if [[ $access == ports ]]; then
  az network nsg rule create -g "$group" --nsg-name "$vm-nsg" -n web --priority 200 --access Allow --protocol Tcp \
    --direction Inbound --destination-port-ranges 80 443 -o none
elif [[ $access != tunnel ]]; then
  die "answer tunnel or ports, and start again"
fi

step "server"
az vm create -g "$group" -n "$vm" --image Ubuntu2404 --size "$size" --os-disk-size-gb "$disk_gb" \
  --storage-sku StandardSSD_LRS --security-type TrustedLaunch --enable-secure-boot true --enable-vtpm true \
  --admin-username "$user" --generate-ssh-keys --assign-identity '[system]' \
  --nsg "$vm-nsg" --nsg-rule NONE --public-ip-sku Standard -o none

step "second place for backups"
subscription=$(az account show --query id -o tsv)
hash=$(printf '%s' "$subscription/$group" | sha256sum | cut -c1-12)
storage=mspbackup$app$hash
az storage account create -g "$group" -n "$storage" -l "$location" --sku Standard_LRS --kind StorageV2 \
  --min-tls-version TLS1_2 --allow-blob-public-access false --allow-shared-key-access false -o none
# Old versions survive if someone overwrites or deletes a backup.
az storage account blob-service-properties update -g "$group" -n "$storage" --enable-versioning true \
  --enable-delete-retention true --delete-retention-days 30 \
  --enable-container-delete-retention true --container-delete-retention-days 30 -o none
az storage container-rm create -g "$group" --storage-account "$storage" -n backups -o none
az storage account management-policy create -g "$group" --account-name "$storage" --policy '{"rules": [{
  "enabled": true, "name": "old-backups", "type": "Lifecycle", "definition": {
    "filters": {"blobTypes": ["blockBlob"]},
    "actions": {"baseBlob": {"delete": {"daysAfterModificationGreaterThan": 90}},
                "version": {"delete": {"daysAfterCreationGreaterThan": 30}}}}}]}' -o none
# The server may add backups and read them, not delete them.
role="MSP backup writer $hash"
scope=$(az storage account show -g "$group" -n "$storage" --query id -o tsv)
if [[ -z $(az role definition list --name "$role" --query '[0].name' -o tsv) ]]; then
  az role definition create --role-definition "{\"Name\": \"$role\", \"Description\": \"Add and read backups, not delete them\",
    \"Actions\": [\"Microsoft.Storage/storageAccounts/blobServices/containers/read\"],
    \"DataActions\": [\"Microsoft.Storage/storageAccounts/blobServices/containers/blobs/read\",
                      \"Microsoft.Storage/storageAccounts/blobServices/containers/blobs/write\",
                      \"Microsoft.Storage/storageAccounts/blobServices/containers/blobs/add/action\"],
    \"AssignableScopes\": [\"/subscriptions/$subscription/resourceGroups/$group\"]}" -o none
fi
identity=$(az vm show -g "$group" -n "$vm" --query identity.principalId -o tsv)
for attempt in 1 2 3 4 5 6; do # a new role takes a while to be known everywhere
  az role assignment create --assignee-object-id "$identity" --assignee-principal-type ServicePrincipal \
    --role "$role" --scope "$scope" -o none 2>/dev/null && break
  [[ $attempt -lt 6 ]] || die "the backup role could not be assigned; delete the resource group $group and start again"
  sleep 20
done

ip=$(az vm show -d -g "$group" -n "$vm" --query publicIps -o tsv)
if [[ $access == ports ]]; then
  read -r -p "Point the web address of the $app at $ip now (an A record), then press Enter: "
fi
answers=$(printf '{"apps": {}, "access": "%s", "offsite": ":azureblob,account=%s,use_msi=true:backups"}' "$access" "$storage")
step "installing"
connect "sudo install -d -m 700 /etc/msp && echo '$answers' | sudo tee /etc/msp/kit.json >/dev/null \
  && curl -fsSLO https://github.com/ace027/custom-rmm/releases/latest/download/install.sh && sudo bash install.sh $app"
step "done. SSH is closed again; to come back: bash azure-setup.sh ssh $app"
