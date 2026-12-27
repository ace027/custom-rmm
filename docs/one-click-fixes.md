# One-click fixes

What each signed fix in `catalog/` does to a device. A technician runs one from the device page or a ticket in the PSA. The agent runs only what was signed, with the choices listed here.

No fix deletes or changes a user's documents.

## Restart a stuck Windows service (`service.restart`)

Stops the chosen service, starts it again and checks that it runs. It deletes nothing and does not change the startup type. If something fails, it tries once more to start the service.

| Choice | Service | What people notice |
| --- | --- | --- |
| `Audiosrv` | Windows Audio | Sound stops for a few seconds, also in a call |
| `BITS` | Background downloads | Downloads pause, then continue |
| `FontCache` | Font cache | Nothing |
| `IntuneManagementExtension` | Intune apps and scripts | An app install in progress may start over |
| `Spooler` | Print spooler | Printing pauses; waiting jobs are kept (use the print queue fix to clear them) |
| `stisvc` | Scanners and cameras | A scan in progress stops |
| `W32Time` | Clock sync | Nothing |
| `WSearch` | Windows Search | Search results are incomplete for a moment |

- A service outside this list cannot be chosen. Changing the list means signing a new version. Left out on purpose: services that cut the connection to the device (network, Wi-Fi, remote desktop), security tools, sign-in, Windows Update (it could interrupt an install) and services that other running services depend on.
- A service that was stopped is started. One that is missing, or disabled, makes the fix fail.
- A service that ignores the stop request for 60 seconds is left as it is, and the fix fails. It does not end the service's process. Use live tools for that.
