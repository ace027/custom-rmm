# Dev server deploy

On every push to `main` (a merged PR, already tested by PR CI), `.github/workflows/deploy-dev.yml` redeploys the stack
(compose project `rmm-dev`) on the home Ubuntu 24.04 VM through a self-hosted runner.
It runs `scripts/dev-up.sh`, the same bring-up as local dev.

## Runner
1. In GitHub: Settings > Actions > Runners > New self-hosted runner (Linux x64). Follow the
   download and `config.sh` steps, and give it the labels `self-hosted,linux,dev-server`.
   A runner serves one repo, so register a separate runner for each repo (PSA and RMM),
   each in its own directory.
2. Run it as a service: `sudo ./svc.sh install <user> && sudo ./svc.sh start`.
3. Let that user run Docker: `sudo usermod -aG docker <user>`, then restart the service.
4. Install what `scripts/dev-up.sh` checks for: docker with the compose and buildx plugins,
   Rust (`cargo`), `openssl`, `curl`, `pkg-config`, `libpcsclite-dev`. Passwordless sudo
   (or running as root) lets it chown the key files to uid 10001.
5. Let the runner user own `/srv/rmm`, because the deploy writes the env file back:
   `sudo chown <runner-user> /srv/rmm`. Without passwordless sudo, chown the keys by hand
   (`dev-up.sh` warns about this):
   `sudo chown 10001:10001 <checkout>/deploy/dev/{recording,webhook}.key`.

## Server env file
Never in git. Create it from the example and set real secrets:

    sudo mkdir -p /srv/rmm
    sudo cp deploy/.env.example /srv/rmm/.env
    sudo chown <runner-user> /srv/rmm/.env && chmod 600 /srv/rmm/.env

Each deploy copies it to `deploy/.env`, runs `dev-up.sh`, and copies it back so generated
values (auth issuer seed, root public keys) persist. The deploy fails with a clear message
if the file is missing. Certs and keys live in `deploy/dev` in the runner workspace, which
the workflow keeps between runs (`clean: false`).

The dev TLS cert covers `localhost`, `rmm.local` and `127.0.0.1`. To reach the server by
another name or IP, set `RMM_DEV_CERT_SANS=IP:192.168.250.10` (plus any DNS name used,
comma-separated) in `/srv/rmm/.env`; the next deploy reissues the server cert with the
same CA, so machines that already trust the CA need no change.

## Sharing the VM with the PSA
The PSA proxy takes host ports 80 and 443, so set `RMM_HTTPS_PORT=8443` in `/srv/rmm/.env`.
No other host port clashes: the RMM's remaining ports are bound to 127.0.0.1 (5432, 4222,
8222 and `RMM_API_PORT`, default 8080) and the PSA publishes nothing else.
