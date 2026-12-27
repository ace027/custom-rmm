#!/usr/bin/env python3
"""Creates the Microsoft sign-in apps for the PSA and the RMM.

Run it in Azure Cloud Shell (https://shell.azure.com, Bash), where you are already signed in, as a
Global Administrator or as Cloud Application Administrator plus Privileged Role Administrator:

    curl -fsSLO https://github.com/ace027/custom-rmm/releases/latest/download/microsoft-setup.py
    python3 microsoft-setup.py

It prints one line per server to paste into its setup. Those lines contain secrets. No server ever
gets your administrator rights. Running it again repairs the same apps and makes new secrets only
if you ask for them with --new-secrets. The old ones keep working until you run it with
--remove-old-secrets. Details: docs/runbooks/entra-setup.md.
"""

import argparse
import base64
import json
import re
import subprocess
import sys
import time
import uuid

GRAPH = "https://graph.microsoft.com/v1.0"
TAG = "msp-server-kit"
GRAPH_APP = "00000003-0000-0000-c000-000000000000"
# Delegated openid, profile, email and User.Read; nothing that reads other people's data.
SIGN_IN_SCOPES = [
    "37f7f235-527c-4136-accd-4a02d197296e",
    "14dad69e-099b-42c9-810b-d002981feec1",
    "64a6cdd6-aab1-4aaf-94b8-3cc8405e90d0",
    "e1fe6dd8-ba31-4d61-89e7-88639da4683d",
]
# Fixed ids, so that running this again finds the same roles.
ID = {name: str(uuid.uuid5(uuid.NAMESPACE_URL, f"https://github.com/ace027/custom-rmm/{name}"))
      for name in ("access_as_user", "RMM.Admin", "RMM.Technician", "RMM.Integration")}  # fmt: skip
STAFF = "PSA staff sign-in (production)"
LINK = "PSA to RMM (production)"
HOST = r"([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z][a-z0-9-]{1,62}"


class Problem(Exception):
    pass


def graph(method, path, body=None):
    cmd = ["az", "rest", "--method", method, "--url", f"{GRAPH}{path}", "-o", "json"]
    if body is not None:
        cmd += ["--headers", "Content-Type=application/json", "--body", json.dumps(body)]
    done = subprocess.run(cmd, capture_output=True, text=True)
    if done.returncode:
        raise Problem(done.stderr.strip()[-800:])
    return json.loads(done.stdout) if done.stdout.strip() else {}


def retry(action):
    """A new app takes some seconds to be known everywhere at Microsoft."""
    for wait in (3, 5, 10, 20, None):
        try:
            return action()
        except Problem:
            if wait is None:
                raise
            time.sleep(wait)


def app(name, settings):
    """Create the app with this name, or bring the existing one in line. Returns it."""
    found = graph("GET", f"/applications?$filter=displayName eq '{name}'")["value"]
    if len(found) > 1:
        raise Problem(f"there are {len(found)} apps named {name}. Delete the wrong ones first")
    if found:
        # An app made by hand, for example for a dev server, is not ours to change.
        if TAG not in found[0].get("tags", []):
            raise Problem(f"an app named {name} exists that this script did not make. Rename one of them first")
        print(f"  {name}: found")
        graph("PATCH", f"/applications/{found[0]['id']}", settings)
        return found[0]
    print(f"  {name}: created")
    return graph(
        "POST", "/applications", {"displayName": name, "signInAudience": "AzureADMyOrg", "tags": [TAG], **settings}
    )


def principal(app_id, **settings):
    """The app's entry under Enterprise applications."""

    def find():
        return graph("GET", f"/servicePrincipals?$filter=appId eq '{app_id}'")["value"]

    found = find()
    entry = found[0] if found else retry(lambda: graph("POST", "/servicePrincipals", {"appId": app_id}))
    if settings:
        retry(lambda: graph("PATCH", f"/servicePrincipals/{entry['id']}", settings))
    return entry["id"]


def assign(who, resource, role):
    """Give a person or an app one role of an app, unless it has it."""
    have = graph("GET", f"/servicePrincipals/{resource}/appRoleAssignedTo?$top=999")["value"]
    if not any(a["principalId"] == who and a["appRoleId"] == role for a in have):
        body = {"principalId": who, "resourceId": resource, "appRoleId": role}
        retry(lambda: graph("POST", f"/servicePrincipals/{resource}/appRoleAssignedTo", body))


def secret(object_id):
    # One year. The reminder to renew it is printed at the end.
    end = time.strftime("%Y-%m-%dT00:00:00Z", time.gmtime(time.time() + 365 * 86400))
    body = {"passwordCredential": {"displayName": "server setup", "endDateTime": end}}
    return retry(lambda: graph("POST", f"/applications/{object_id}/addPassword", body))["secretText"]


def remove_old_secrets():
    """Keep only the newest secret of each app that this script made."""
    for name in (STAFF, LINK):
        found = graph("GET", f"/applications?$filter=displayName eq '{name}'")["value"]
        if len(found) != 1 or TAG not in found[0].get("tags", []):
            raise Problem(f"there is no app named {name} that this script made")
        old = sorted(found[0]["passwordCredentials"], key=lambda c: c["startDateTime"])[:-1]
        for entry in old:
            graph("POST", f"/applications/{found[0]['id']}/removePassword", {"keyId": entry["keyId"]})
        print(f"  {name}: removed {len(old)} old, kept the newest")


def rmm_api():
    settings = {
        "api": {
            "requestedAccessTokenVersion": 2,
            "oauth2PermissionScopes": [{
                "id": ID["access_as_user"], "value": "access_as_user", "type": "User", "isEnabled": True,
                "adminConsentDisplayName": "Use the RMM as the signed-in technician",
                "adminConsentDescription": "Lets the PSA act in the RMM with the technician's own role.",
                "userConsentDisplayName": "Use the RMM as you",
                "userConsentDescription": "Lets the PSA act in the RMM with your own role.",
            }],
        },
        "appRoles": [
            {"id": ID[value], "value": value, "displayName": label, "description": label, "isEnabled": True,
             "allowedMemberTypes": [member]}
            for value, label, member in (
                ("RMM.Admin", "RMM Admin", "User"),
                ("RMM.Technician", "RMM Technician", "User"),
                ("RMM.Integration", "RMM Integration", "Application"),
            )
        ],
    }  # fmt: skip
    api = app("RMM API (production)", settings)
    retry(lambda: graph("PATCH", f"/applications/{api['id']}", {"identifierUris": [f"api://{api['appId']}"]}))
    # Only people and apps with a role get in.
    return api, principal(api["appId"], appRoleAssignmentRequired=True), settings["api"]


def access(resource, ids, kind):
    return {"resourceAppId": resource, "resourceAccess": [{"id": i, "type": kind} for i in ids]}


def setup(psa_host, rmm_host, new_secrets):
    account = json.loads(
        subprocess.run(["az", "account", "show", "-o", "json"], capture_output=True, text=True).stdout or "{}"
    )
    tenant = account.get("tenantId")
    if not tenant:
        raise Problem("sign in first: az login")
    me = graph("GET", "/me")
    print(f"Signed in as {me['userPrincipalName']}. Creating the apps:")

    api, api_principal, api_settings = rmm_api()
    assign(me["id"], api_principal, ID["RMM.Admin"])

    base = f"https://{psa_host}/api/v1"
    staff = app(STAFF, {
        "web": {"redirectUris": [f"{base}/auth/callback", f"{base}/onboarding/consent/callback",
                                 f"{base}/auth/rmm/callback"]},
        "requiredResourceAccess": [access(GRAPH_APP, SIGN_IN_SCOPES, "Scope"),
                                   access(api["appId"], [ID["access_as_user"]], "Scope")],
    })  # fmt: skip
    principal(staff["appId"])
    # The PSA may ask for a technician's RMM access without a consent screen for each of them.
    allowed = [{"appId": staff["appId"], "delegatedPermissionIds": [ID["access_as_user"]]}]
    retry(
        lambda: graph(
            "PATCH", f"/applications/{api['id']}", {"api": {**api_settings, "preAuthorizedApplications": allowed}}
        )
    )

    link = app(LINK, {"requiredResourceAccess": [access(api["appId"], [ID["RMM.Integration"]], "Role")]})
    assign(principal(link["appId"]), api_principal, ID["RMM.Integration"])

    def secret_of(entry):
        """A new app needs one. An existing one keeps the secret that its server already has."""
        return secret(entry["id"]) if new_secrets or not entry.get("passwordCredentials") else ""

    rmm = {
        "RMM_ENTRA_TENANT_ID": tenant,
        "RMM_ENTRA_AUDIENCE": api["appId"],
        "RMM_INTEGRATION_APP_IDS": f"{staff['appId']},{link['appId']}",
        "RMM_WEBHOOK_HOST_ALLOWLIST": psa_host,
    }
    psa = {
        "ENTRA_TENANT_ID": tenant,
        "ENTRA_CLIENT_ID": staff["appId"],
        "ENTRA_CLIENT_SECRET": secret_of(staff),
        "RMM_WS_ORIGIN": f"wss://{rmm_host}",
    }
    connection = {
        "Base URL": f"https://{rmm_host}",
        "Tenant ID": tenant,
        "Client ID": link["appId"],
        "Client secret": secret_of(link) or "(unchanged)",
        "App ID URI": f"api://{api['appId']}",
    }
    return rmm, {k: v for k, v in psa.items() if v}, connection


def line(answers):
    """One line to paste. Encoded so that it survives copying, not to hide anything."""
    return base64.urlsafe_b64encode(json.dumps(answers).encode()).decode()


def ask(question):
    while True:
        value = input(f"{question}: ").strip().lower()
        if re.fullmatch(HOST, value):
            return value
        print("That is not a web address such as psa.example.com. Try again.")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--psa-host")
    parser.add_argument("--rmm-host")
    parser.add_argument("--new-secrets", action="store_true", help="also make new secrets for apps that have one")
    parser.add_argument("--remove-old-secrets", action="store_true", help="keep only the newest secret of each app")
    args = parser.parse_args()
    if args.remove_old_secrets:
        if args.new_secrets:
            raise Problem("first make new secrets and give them to the servers, then remove the old ones")
        print("This stops every secret but the newest. The PSA server and its RMM connection must use the newest.")
        if input("Type remove to go on: ").strip() != "remove":
            raise Problem("stopped; nothing was removed")
        return remove_old_secrets()
    hosts = [args.psa_host or ask("Web address of the PSA"), args.rmm_host or ask("Web address of the RMM")]
    if not all(re.fullmatch(HOST, h) for h in hosts):
        raise Problem("the web addresses must look like psa.example.com")
    rmm, psa, connection = setup(*hosts, args.new_secrets)
    print("\nPaste this when the RMM server's setup asks for it:\n\n" + line(rmm))
    print("\nPaste this when the PSA server's setup asks for it. IT CONTAINS A SECRET:\n\n" + line(psa))
    print("\nLater, in the PSA under Integrations > custom RMM. ALSO SECRET:\n")
    for name, value in connection.items():
        print(f"  {name:14} {value}")
    print("\nThe secrets work for one year. Put a reminder in your calendar for eleven months from now:")
    print("run this again with --new-secrets, then: sudo mspctl set psa ENTRA_CLIENT_SECRET")
    print("When both work with the new ones, stop the old ones: run this with --remove-old-secrets.")
    print("Give each technician the role RMM Technician. In Entra: Enterprise applications >")
    print("RMM API (production) > Users and groups.")
    print("Close this window when you have pasted everything.")


if __name__ == "__main__":
    try:
        main()
    except Problem as err:
        sys.exit(f"microsoft-setup: {err}")
