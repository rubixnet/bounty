# Deploying `traction-server`

Axum serves the public origin with embedded migrations and Caddy for TLS. A standalone Next.js process serves the website behind Axum on the same host. **No Docker is required.** Provisioning is a human step. Use the [Step 6 cost and capacity model](step-6-cost.md) for the host quote and launch budget.

## What you need

- The priced launch candidate is one Hetzner AX42-1 in Falkenstein for normal and peak. Install Postgres 17 and Caddy 2 on the Linux host.
- A Cloudflare R2 bucket and an S3 API token for it (Audit Bundles and `pg_dump` backups).
- A domain pointing at the host.
- A Hack Club Auth OIDC client (`client_id` and secret).
- Optional: a GitHub App (below) and a CI Ed25519 key (below).

## 1. The binary

Build on a Linux machine (or take the release workflow's artifact, `.github/workflows/release.yml`):

```sh
cargo build --release -p traction-server
sudo install -m 0755 target/release/traction-server /usr/local/bin/traction-server
```

The migrations in `crates/traction-server/migrations/` are compiled into the binary and applied at start-up (`sqlx::migrate!`), and the monthly partitions are created at start-up and daily. Nothing else has to be run against the database.

### Website

After publishing the GitHub release, build from the matching revision at the repository root on the deployment platform. Use Node 22, npm 11, Python 3.11+ and curl. The npm workspaces cover only the web app and design seam. The root overrides select the published v2 components and tokens because the v2 theme requests unavailable v1 packages.

```sh
npm ci &&
npm run build:release -w apps/web &&
cd apps/web/.next/standalone &&
HOSTNAME=127.0.0.1 PORT=3000 TRACTION_AXUM_PORT=8080 node apps/web/server.js
```

Deploy the entire `standalone` directory, including hidden directories. Run that last command under a process supervisor without database or provider credentials. Keep the port private. Set `[server] web_port` to the same port and `public_url` to the public HTTPS origin. Omitting `web_port` keeps an API-only deployment. Axum always owns `/auth`, `/v1`, `/api`, `/review` and their descendants. It proxies web GET and HEAD requests, including `/_next/`, to loopback.

Set `TRACTION_AXUM_PORT` to Axum’s loopback port when it differs from 8080. Next.js uses that port for public profile reads and to redeem one-time dashboard render references. Honor Axum’s `no-store` directive on profile and owner pages, React responses and the corresponding APIs. Keep SSE responses streaming through any public reverse proxy.

Account sign-in starts at `/sign-in` and uses the registered Hack Club redirect URI `<public_url>/auth/callback`. Axum sets a 30-minute host-only session and returns the browser to `/dashboard`. Axum authenticates the initial page and the browser’s subsequent dashboard reads and SSE connection. Set `public_url` to the exact browser origin for same-origin dashboard reads and CSRF-protected sign-out. Device Pairing and reviewer sign-in retain their own entry points.

Set the independently obtained `TRACTION_RELEASE_GPG_FINGERPRINT` before running `build:release`. Deploy only after `build:release` succeeds on the exact release commit. The four [install commands](releases.md) download directly from the GitHub release for the Cargo workspace tag. Keep earlier tagged assets unchanged so copied commands keep working after web upgrades. The build compares the published installers with the matching source files, checks the release revision and detached OpenPGP signature, verifies the installers, metadata, eight native archives and Homebrew cask against the published `SHA256SUMS`, and checks both macOS URLs and hashes in the cask. The release workflow checks the rendered links against assembled candidate bytes before publication and verifies the actual GitHub downloads after publication. The packaged site and the Axum Reviewer UI link to the exact source archive for their build revision. The public origin serves the AGPLv3 license and notices. Publish the corresponding-source archive with the binaries and keep it available for as long as that revision is distributed or served. For a modified deployment, publish its own source archive and set `TRACTION_CORRESPONDING_SOURCE_URL` to its revision-addressed HTTPS archive before building both the production web app and `traction-server`. [Source distribution policy](source-distribution.md)

To test from the repository root after `npm ci`, run `npm exec -- playwright install chromium --only-shell` then `npm test -w apps/web`. This builds the package and runs Chromium through the real Axum router on ephemeral loopback ports. A loopback release mirror checks the copied command across upgrades without executing the installer. Set `TRACTION_TEST_DATABASE_URL` to a disposable PostgreSQL 17 instance with database creation privileges and `TRACTION_REQUIRE_DB=1` to require the signed-in reviewer check. Without a database, the anonymous check still runs.

### Local sign-in demo

Use a disposable PostgreSQL 17 database. From the repository root, build and start the same standalone web package used for deployment.

```sh
npm ci
npm run build -w apps/web
HOSTNAME=127.0.0.1 PORT=3000 node apps/web/.next/standalone/apps/web/server.js
```

In another terminal set `TRACTION_DEMO_DATABASE_URL` to the disposable database's connection string and start the demo server.

```sh
cargo run -p traction-server --features local-oidc --bin traction-oidc-demo -- --web-port 3000
```

Open `http://127.0.0.1:8080/sign-in` and choose **Login with Hack Club**. The demo starts a separate loopback issuer with the fixture account Ada Lovelace. It runs the authorization-code and PKCE exchange through the real Axum callback, then opens the dashboard. `--invalid-token issuer` or `--invalid-token signature` makes the demo issuer send a token that Axum rejects.

For the automated checks set `TRACTION_TEST_DATABASE_URL` to a disposable PostgreSQL 17 instance with database creation privileges. Run the commands below from the repository root. The tests run sign-in, Project connections, visibility withdrawal and live dashboard recovery through the packaged Next.js app and Axum, with the local issuer and GitHub boundary.

```sh
npm ci
npm run build -w apps/web
npm exec -- playwright install chromium --only-shell
cargo test -p traction-server --features local-oidc --test browser_oidc -- --ignored --nocapture --test-threads=1
```

Production starts with `traction-server --config /etc/traction/traction-server.toml`. That binary requires `[auth] provider = "hackclub"` and rejects HTTP and loopback issuer, authorization, token, and key URLs. The release build includes only the production server.

## 2. Postgres

```sh
sudo -u postgres createuser traction
sudo -u postgres createdb -O traction traction
sudo -u postgres psql -c "ALTER USER traction PASSWORD '<generated>'"
```

The connection string goes in a secret file, not in the config (the server refuses a config with an inline secret):

```sh
sudo install -d -m 0750 -o root -g traction /etc/traction
echo 'postgres://traction:<generated>@127.0.0.1/traction' | sudo tee /etc/traction/database-url >/dev/null
sudo chown root:traction /etc/traction/database-url && sudo chmod 0640 /etc/traction/database-url
```

## 3. Configuration: `/etc/traction/traction-server.toml`

Secrets are only ever `*_env` or `*_file` references. Public keys may be inline.

```toml
[server]
bind = "127.0.0.1:8080"
web_port = 3000
public_url = "https://traction.example.com"
database_url_file = "/etc/traction/database-url"

[auth]
provider = "hackclub"
client_id = "<hack club client id>"
client_secret_file = "/etc/traction/oidc-client-secret"
# Defaults assume Doorkeeper paths under the issuer. They are UNVERIFIED
# against the live Hack Club IdP: check them once and override if needed.
# authorization_endpoint = "https://auth.hackclub.com/oauth/authorize"
# token_endpoint         = "https://auth.hackclub.com/oauth/token"
# jwks_uri               = "https://auth.hackclub.com/oauth/discovery/keys"

[roles]
reviewers = []        # OIDC `sub`s
admins    = []

[blob]
provider = "r2"
r2_endpoint = "https://<account id>.r2.cloudflarestorage.com"
r2_bucket = "traction-bundles"
r2_access_key_id_env = "TRACTION_R2_ACCESS_KEY_ID"
r2_secret_access_key_file = "/etc/traction/r2-secret"

[provenance]
# Public keys of the CI signing key(s); see "Build provenance" below.
ci_public_keys = ["<64 hex digits>"]

[github]
app_id = "<numeric app id>"
private_key_file = "/etc/traction/github-app.pem"
client_id = "<github app client id>"
client_secret_file = "/etc/traction/github-client-secret"

[jev]
# Off by default (HeuristicEngine only, no network). Every other key, the
# questions and colour mappings included, defaults to
# crates/traction-server/jev.default.toml; set only what you change.
enabled = false
api_key_file = "/etc/traction/typesafe-api-key"   # or api_key_env (default TYPESAFE_API_KEY)
monthly_spend_limit_usd = 40.0
spend_safety_margin = 0.05   # reservations stop at limit x (1 - margin)
spend_ledger_file = "/var/lib/traction/jev-spend.json"
[heuristic]
[anchor_policy]
```

Keep the secret files `0640 root:traction`.

## 4. `systemd`: `/etc/systemd/system/traction-server.service`

```ini
[Unit]
Description=Traction server
After=network-online.target postgresql.service
Wants=network-online.target

[Service]
User=traction
Group=traction
Environment=TRACTION_R2_ACCESS_KEY_ID=<r2 access key id>
ExecStart=/usr/local/bin/traction-server --config /etc/traction/traction-server.toml
Restart=on-failure
RestartSec=3
# The server needs no privileges.
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
PrivateTmp=true
LimitNOFILE=65536

[Install]
WantedBy=multi-user.target
```

```sh
sudo useradd --system --no-create-home --shell /usr/sbin/nologin traction
sudo systemctl daemon-reload && sudo systemctl enable --now traction-server
journalctl -u traction-server -f
```

`LimitNOFILE` matters: peak concurrency is about 1,500 simultaneous device connections.

## 5. Caddy (TLS): `/etc/caddy/Caddyfile`

```caddyfile
traction.example.com {
	encode zstd gzip
	# Anchors and heartbeats are small; the local blob route (not used with R2)
	# carries whole bundles, so keep the cap above [blob] max_bytes (64 MB).
	request_body {
		max_size 70MB
	}
	reverse_proxy 127.0.0.1:8080
}
```

Caddy obtains and renews the certificate itself. The server is bound to loopback and is reached only through Caddy. Open ports 80 and 443 only.

The server's local-ingestion hardening (Origin and Host checks) applies to the daemon's loopback bus, not this server, so nothing extra is configured on the proxy.

## 6. Backups: `pg_dump` to R2

A daily timer. `rclone` (or the `aws` CLI against the R2 endpoint) uploads the dump; keep 7 daily, 4 weekly and 3 monthly copies with an R2 lifecycle rule. The cost model prices exactly this.

```sh
#!/bin/sh
# /usr/local/sbin/traction-backup
set -eu
f="traction-$(date -u +%Y%m%dT%H%M%SZ).dump"
pg_dump --format=custom --compress=9 --dbname=traction --file="/var/backups/$f"
rclone copyto "/var/backups/$f" "r2:traction-backups/daily/$f"
rm -f "/var/backups/$f"
```

Restore with `pg_restore --clean --dbname=traction <file>`. Test a restore before relying on it.

## 7. Build provenance (soft)

When `TRACTION_CI_SIGNING_SEED` is configured, release CI signs `{version, git_commit, target_triple}` with a CI Ed25519 key. The signed statement is compiled into the daemon (`TRACTION_BUILD_STATEMENT`) and sent at pairing and on the first heartbeat after each start. The server tags the device `ci_signed` when it recognizes and verifies the statement. With an empty seed the daemon sends no statement and is tagged `self_built`. Both configurations produce release archives with checksums. [Release archives and verification](releases.md)

1. Generate a 32-byte seed: `openssl rand -hex 32`. Store it only as the repository secret `TRACTION_CI_SIGNING_SEED`.
2. Print the public key with the same helper the workflow uses: `TRACTION_CI_SIGNING_SEED=<seed> cargo run -p traction-core --bin traction-sign-build -- --public-key`. Put it in `[provenance] ci_public_keys`. A rotation lists both keys for a while.

**The tag is soft.** The statement can be copied verbatim into a fork's binary, so `ci_signed` is a hint, not proof of what runs. A `self_built` device is sent to a standard spot-check (Yellow) and never to Red.

## 8. GitHub App (optional linking)

Tracking and merging work without GitHub. Submission Eligibility requires a public Linked Repo (ADR 0002).

1. Register a GitHub App with read-only **Metadata** and **Contents** repository permissions. Set the callback URL to `<public_url>/auth/github/callback` using the exact public HTTPS origin. Leave **Request user authorization (OAuth) during installation** off and disable the webhook. Select **Any account** if users need to install the App on their own accounts. Traction starts authorization when an owner chooses a Project. [GitHub App web flow](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-a-user-access-token-for-a-github-app)
2. Generate an App private key and a client secret. Set the numeric App ID and the separate client ID under `[github]`. Supply the PEM and client secret to Axum through the files above or via `private_key_env` and `client_secret_env` (defaults `TRACTION_GITHUB_APP_PRIVATE_KEY` and `TRACTION_GITHUB_CLIENT_SECRET`). Keep them out of Next.js and omit callback query strings from access logs.
3. Share the installation link `https://github.com/apps/<app-slug>/installations/new` with users. Install the App on the selected repository. From **Dashboard → Project connections**, enter `owner/name` and authorize with a GitHub account that has push access. Finish within ten minutes in the same signed-in browser. Starting another link in that session replaces the pending request. If authorization fails, check the callback URL, installation and push access, then start again.

Axum exchanges the code and discards the user token after checking access. Installation tokens fetch commit IDs, timestamps and author matches. Device callers keep `POST /v1/github/link`, `POST /v1/github/projects/{id}/sync` and `DELETE /v1/github/projects/{id}` with the original App ID and key.

## 9. Checks after deploy

```sh
curl -sS https://traction.example.com/v1/me          # 401 {"error":"unauthorized"}
systemctl status traction-server
sudo -u postgres psql traction -c '\dt'              # migrated tables, monthly partitions
```

## 10. Verify capacity and the hosting ceiling

Use the [Step 6 mixed-load workflow and deployed fixture procedure](mixed-load.md#running-on-a-deployed-fixture). Run the normal 200 req/s and peak 765 req/s stages as separate fixture runs on the same priced machine. Include Caddy, Axum, standalone Next.js, Postgres and the object store in the evidence, and use a separate fixture database and bucket for each run. Preserve the raw reports, usable RAID 1 capacity, uplink and host quote.

Reproduce the [cost gate](step-6-cost.md#reproduce-the-gate) with the matching CI reports and priced-host measurements before public signup. The maximum is **$300 normal and $500 peak in any modeled billing month**, including the month with full setup and annual domain charges. Compare the actual quote, taxes, currency and account fees with the [production billing requirements](step-6-cost.md#production-billing-requirements).

Confirm the R2 storage and request controls and the email quota and overage settings before opening access. The existing Jev spend limit applies to Jev usage. A calculator pass and Cloudflare budget alerts alone leave pay-as-you-go charges able to exceed the modeled amount.


### Private pilot and recovery

After approval, use a dedicated Ubuntu x86-64 host and a pilot-only network
or access list. Route Caddy to Axum and keep Next.js and PostgreSQL 17
private. Register the pilot HTTPS callback with Hack Club and verify the
live issuer endpoints in the operator session. Configure the pilot GitHub App
for a consenting public fixture repository and allowlist the reviewer
accounts explicitly. Keep provider credentials out of the checkout and
use a private R2 bucket scoped to this pilot. Confirm both access grants
and denials in fresh browser sessions.

Create a consistent `pg_dump -Fc` backup. Make a second disposable
database, restore with `pg_restore --single-transaction --exit-on-error`,
and verify schema, user and Work Bucket counts and access against the
restored copy. Test one consented test Archive and its R2 object against the
restored database. Record backup and restore time, revision, checksums and
recovery limits without including object keys, account names or secrets.
Keep the measured 200 and 765 offered req/s fixture stages away from pilot
participants and their database and bucket.

On an isolated device profile, walk through the verified published
installer, sign-in, Pairing, short and longer multi-Project work, settled
totals, public-repository linking, public withdrawal, opt-out, redaction,
submission and allowed reviewer access. Capture the relevant revision,
hardware, Telemetry Tier, durations and evidence limits. Keep personal
history separate. Any external event submission requires later owner
approval of both destinations and the exact evidence.
