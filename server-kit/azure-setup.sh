#!/bin/bash
# Creates one Azure server and starts the installer on it. COSTS MONEY every month; it shows the
# price and asks first. Run it in Azure Cloud Shell (https://shell.azure.com, Bash), as Owner of the
# subscription. Details: docs/runbooks/deployment.md.
#   curl -fsSLO https://github.com/ace027/custom-rmm/releases/latest/download/azure-setup.sh
#   bash azure-setup.sh create rmm|psa    create the server and install the app; again: carry on
#   bash azure-setup.sh ssh rmm|psa       open SSH for this session only, and connect
#   bash azure-setup.sh close rmm|psa     close SSH, if a session was cut off
# Optional: LOCATION (default westus3), SIZE, DISK_GB (default 64).
set -euo pipefail

die() { echo "azure-setup.sh: $*" >&2; exit 1; }
step() { echo "==> $*"; }
[[ $# -eq 2 && $1 =~ ^(create|ssh|close)$ && $2 =~ ^(rmm|psa)$ ]] || die "use: azure-setup.sh create|ssh|close rmm|psa"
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

releases=https://github.com/ace027/custom-rmm/releases/latest/download
key=$HOME/.ssh/msp-server
ssh_open="" # not empty while the rule may be there
paying=""   # not empty while a server exists whose setup is not finished

close_ssh() {
  ssh_open=""
  local left
  for _ in 1 2 3; do
    az network nsg rule delete -g "$group" --nsg-name "$vm-nsg" -n ssh -o none 2>/dev/null || true
    if left=$(az network nsg rule list -g "$group" --nsg-name "$vm-nsg" --query "[?name=='ssh'].name" -o tsv) \
      && [[ -z $left ]]; then
      step "SSH is closed"
      return
    fi
    sleep 3
  done
  cat >&2 <<TEXT

WARNING: SSH MAY STILL BE OPEN on $vm, for the address of this session. Close it with:
  az network nsg rule delete -g $group --nsg-name $vm-nsg -n ssh
TEXT
  return 1
}

on_exit() {
  local code=$?
  trap '' HUP INT TERM # an impatient Ctrl+C must not leave SSH open
  set +e
  if [[ -n $ssh_open ]]; then close_ssh || code=1; fi
  if [[ -n $paying ]]; then
    cat >&2 <<TEXT

NOT FINISHED. The server $vm may exist already, and COSTS MONEY every month until you delete it.
  Carry on:           bash azure-setup.sh create $app
  Delete everything:  az group delete -n $group
If this script is gone: curl -fsSLO $releases/azure-setup.sh
TEXT
    [[ $code -ne 0 ]] || code=1
  fi
  exit "$code"
}
trap on_exit EXIT

login() { ssh -i "$key" -o IdentitiesOnly=yes -o StrictHostKeyChecking=accept-new -o ServerAliveInterval=30 "$@"; }
# Cloud Shell without storage forgets its files, so the key is made again when it is missing.
make_key() {
  [[ -s $key && -s $key.pub ]] && return
  rm -f "$key" "$key.pub"
  install -d -m 700 "$HOME/.ssh"
  ssh-keygen -q -t ed25519 -N "" -C msp-server -f "$key"
}
reach() { # address; fails at once if the server does not know the key
  local said=""
  for _ in $(seq 1 30); do
    said=$(login -o BatchMode=yes -o ConnectTimeout=5 "$user@$1" true 2>&1 </dev/null) && return
    [[ $said == *"Permission denied"* ]] && return 1
    sleep 5
  done
  die "could not connect to $vm: $said"
}
connect() { # command to run there, or nothing for a shell
  local mine ip
  mine=$(curl -fsS --proto '=https' https://api.ipify.org) || die "could not find this session's address"
  [[ $mine =~ ^[0-9.]+$ ]] || die "could not find this session's address"
  make_key
  step "opening SSH for $mine only, until you disconnect. If this window is cut off: bash azure-setup.sh close $app"
  ssh_open=1
  az network nsg rule create -g "$group" --nsg-name "$vm-nsg" -n ssh --priority 100 --access Allow --protocol Tcp \
    --direction Inbound --source-address-prefixes "$mine/32" --destination-port-ranges 22 -o none
  ip=$(az vm show -d -g "$group" -n "$vm" --query publicIps -o tsv)
  if ! reach "$ip"; then
    step "giving the server this session's new key"
    az vm user update -g "$group" -n "$vm" --username "$user" --ssh-key-value "$key.pub" -o none
    reach "$ip" || die "$vm does not accept the key"
  fi
  login -t "$user@$ip" "$@"
}

state="" access=""
exists=$(az group exists -n "$group")
if [[ $exists == true ]]; then
  state=$(az vm list -g "$group" --query "[?name=='$vm'].provisioningState" -o tsv)
  location=$(az group show -n "$group" --query location -o tsv)
  # The answer to "How will people reach it?", from an earlier run.
  access=$(az group show -n "$group" --query tags.access -o tsv)
fi
if [[ $command != create ]]; then
  [[ -n $state ]] || die "there is no $vm in this subscription"
  if [[ $command == ssh ]]; then connect; else close_ssh; fi
  exit
fi

if [[ -n $state ]]; then
  paying=1
  step "$vm exists already, and costs money every month. Carrying on with its setup"
  [[ $state == Succeeded ]] || die "Azure says that $vm is not ready: $state. Try again in some minutes, or delete it"
else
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
  [[ $answer == create ]] || die "stopped; no server was created"
fi

if [[ ! $access =~ ^(tunnel|ports)$ ]]; then
  read -r -p "How will people reach it? tunnel (Cloudflare, no open ports) or ports: " access
  [[ $access =~ ^(tunnel|ports)$ ]] || die "answer tunnel or ports, and start again"
  az group create -n "$group" -l "$location" --tags "access=$access" -o none
fi

step "network"
# Creating a network security group again would empty it.
if [[ -z $(az network nsg list -g "$group" --query "[?name=='$vm-nsg'].name" -o tsv) ]]; then
  az network nsg create -g "$group" -n "$vm-nsg" -o none
fi
if [[ $access == ports ]]; then
  az network nsg rule create -g "$group" --nsg-name "$vm-nsg" -n web --priority 200 --access Allow --protocol Tcp \
    --direction Inbound --destination-port-ranges 80 443 -o none
fi

if [[ -z $state ]]; then
  step "server"
  make_key
  paying=1
  az vm create -g "$group" -n "$vm" --image Ubuntu2404 --size "$size" --os-disk-size-gb "$disk_gb" \
    --storage-sku StandardSSD_LRS --security-type TrustedLaunch --enable-secure-boot true --enable-vtpm true \
    --admin-username "$user" --ssh-key-values "$key.pub" --assign-identity '[system]' \
    --nsg "$vm-nsg" --nsg-rule NONE --public-ip-sku Standard -o none
fi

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
group_scope=/subscriptions/$subscription/resourceGroups/$group
scope=$(az storage account show -g "$group" -n "$storage" --query id -o tsv)
if [[ -z $(az role definition list --name "$role" --scope "$group_scope" --query '[0].name' -o tsv) ]]; then
  az role definition create --role-definition "{\"Name\": \"$role\", \"Description\": \"Add and read backups, not delete them\",
    \"Actions\": [\"Microsoft.Storage/storageAccounts/blobServices/containers/read\"],
    \"DataActions\": [\"Microsoft.Storage/storageAccounts/blobServices/containers/blobs/read\",
                      \"Microsoft.Storage/storageAccounts/blobServices/containers/blobs/write\",
                      \"Microsoft.Storage/storageAccounts/blobServices/containers/blobs/add/action\"],
    \"AssignableScopes\": [\"$group_scope\"]}" -o none
fi
identity=$(az vm show -g "$group" -n "$vm" --query identity.principalId -o tsv)
have=$(az role assignment list --scope "$scope" --query "[?principalId=='$identity' && roleDefinitionName=='$role'].id" -o tsv)
if [[ -z $have ]]; then
  for attempt in 1 2 3 4 5 6; do # a new role takes a while to be known everywhere
    said=$(az role assignment create --assignee-object-id "$identity" --assignee-principal-type ServicePrincipal \
      --role "$role" --scope "$scope" -o none 2>&1) && break
    [[ $attempt -lt 6 ]] || die "the backup role could not be assigned: $said"
    sleep 20
  done
fi

ip=$(az vm show -d -g "$group" -n "$vm" --query publicIps -o tsv)
if [[ $access == ports ]]; then
  read -r -p "Point the web address of the $app at $ip now (an A record), then press Enter: "
fi
answers=$(printf '{"apps": {}, "access": "%s", "offsite": ":azureblob,account=%s,use_msi=true:backups"}' "$access" "$storage")
step "installing"
# Answers that are there already hold more than these: they stay.
connect "sudo install -d -m 700 /etc/msp \
  && { sudo test -s /etc/msp/kit.json || echo '$answers' | sudo tee /etc/msp/kit.json >/dev/null; } \
  && curl -fsSLO $releases/install.sh && sudo bash install.sh $app"
paying=""
close_ssh
step "done. To come back: bash azure-setup.sh ssh $app"
echo "    If this script is gone: curl -fsSLO $releases/azure-setup.sh"
