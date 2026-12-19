# Deployment

CoMind needs one PostgreSQL database and one `comind-server` process
reachable over HTTPS. The recommended setup is **Supabase** (database) +
**Railway** (server). Both have free or low-cost tiers. Nothing below is
provisioned automatically; you create the accounts and resources yourself.

## 1. Database: Supabase

1. Create a project at <https://supabase.com/dashboard> and save the database
   password.
2. Open **Project Settings → Database → Connection string** and copy the
   **Session pooler** URI (port 5432). It looks like
   `postgresql://postgres.<project-ref>:<password>@aws-0-<region>.pooler.supabase.com:5432/postgres`.
   Append `?sslmode=require`.
3. That's all. The server applies its migration on first start (into the
   `comind` schema, which the Supabase Data API does not expose). To migrate
   ahead of time: `DATABASE_URL=… cargo run -p comind-server -- migrate`.

Notes:
- The migration creates a `comind_app` role and grants it to the connecting
  role (`postgres`), which is what lets each request run under row-level
  security. If you connect as a different role, run
  `grant comind_app to <that role>;` once.
- Using the **transaction** pooler (port 6543) works too; set
  `DB_STATEMENT_CACHE=false`.
- Any PostgreSQL ≥ 14 works the same way (RDS, Neon, Cloud SQL, self-hosted).

## 2. Server: Railway

1. Push this repository to GitHub (or use `StackViper/CoMind`).
2. In Railway: **New Project → Deploy from GitHub repo**. Railway detects the
   `Dockerfile` and `railway.json` (health check on `/health`).
3. Under **Variables**, set:

   | Variable | Value |
   |---|---|
   | `DATABASE_URL` | the Supabase session-pooler URI with `?sslmode=require` |
   | `TEAM_CREATION_TOKEN` | a long random string (`openssl rand -hex 24`). Only people with it can create teams. |
   | `PUBLIC_URL` | optional; defaults to `https://$RAILWAY_PUBLIC_DOMAIN` |

   `PORT` and `RAILWAY_*` variables are provided by Railway; `TRUST_PROXY` is
   enabled automatically on Railway so per-IP rate limits see real client IPs.
4. **Settings → Networking → Generate Domain** to get an HTTPS URL, or attach
   a custom domain (then set `PUBLIC_URL` to it).
5. Verify: `curl https://<your-domain>/health` → `{"status":"ok",…}`.

Create the first team from any machine with the plugin installed:

```
/comind:create-team https://<your-domain> "Acme" "Alice" acme-api
```

(pass the creation token when asked, or run
`comind create-team --server https://<your-domain> --team Acme --name Alice --project acme-api --creation-token <token>`).

### Scaling notes

- The server is stateless (stateless MCP, no sessions), so it can run several
  replicas, but rate limits are in memory per replica. Keep `numReplicas: 1`
  until you need more, then move rate limiting to a shared store.
- `DB_MAX_CONNECTIONS` defaults to 10 per replica; keep the total under your
  database plan's limit.

## Self-hosting with Docker

```bash
docker build -t comind-server .
docker run -p 8787:8787 \
  -e DATABASE_URL='postgres://user:pass@db-host:5432/comind?sslmode=require' \
  -e PUBLIC_URL='https://comind.internal.example.com' \
  -e TEAM_CREATION_TOKEN='…' \
  comind-server
```

Put it behind a TLS-terminating proxy and set `TRUST_PROXY=true`. The client
refuses plain `http://` for anything except `localhost`.

## Releasing client binaries

The plugin launcher (`plugin/scripts/comind`) downloads
`comind-<version>-<target>.tar.gz` from the GitHub release `v<version>` and
verifies it against `SHA256SUMS`. To publish a release:

1. Bump the version in `Cargo.toml` (`workspace.package.version`),
   `plugin/.claude-plugin/plugin.json`, `.claude-plugin/marketplace.json` and
   `VERSION=` in `plugin/scripts/comind`.
2. Commit, then `git tag v<version> && git push origin v<version>`.
3. `.github/workflows/release.yml` builds macOS (arm64, x86_64) and Linux
   (x86_64, arm64, glibc) binaries, computes checksums and creates the
   release.

Until a release exists, developers can install the binary with
`cargo install --git https://github.com/StackViper/CoMind comind` (the launcher
finds it on `PATH` or in `~/.cargo/bin`).

## Environment reference

See [`.env.example`](../.env.example) for every server and client variable.
