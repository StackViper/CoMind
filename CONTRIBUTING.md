# Contributing to CoMind

Thanks for helping. Bug reports, ideas and pull requests are all welcome.
For anything bigger than a small fix, please open an issue first so we can
agree on the approach before you spend time on it.

**Security problems:** please do not open a public issue. Report them
privately as described in [docs/SECURITY.md](docs/SECURITY.md#reporting).

## Set up

You need Rust 1.88 or newer and either Docker or PostgreSQL 14+.

```bash
git clone https://github.com/StackViper/CoMind && cd CoMind
./scripts/dev.sh        # Postgres in Docker + server on http://localhost:8787
```

`dev.sh` also builds the `comind` client, so the plugin in `./plugin` uses
your checkout. To try your changes inside Claude Code:

```bash
cargo build --release -p comind
claude --plugin-dir ./plugin
```

To act as several teammates on one machine, give each terminal its own
identity: `export COMIND_HOME=/tmp/alice COMIND_CREDENTIAL_STORE=file`.

## Before you open a pull request

CI runs exactly these, so running them first saves a round trip:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked     # needs the dev Postgres (DATABASE_URL defaults to it)
```

If you change the plugin, also run `claude plugin validate ./plugin`.

### What the tests cover

| Suite | Real | Simulated |
|---|---|---|
| `comind-core` unit tests (25) | Redaction, keywords, validation, formatting | — |
| `comind-server/tests/rls.rs` (5) | Postgres 17, raw SQL as `comind_app` | — |
| `comind-server/tests/services.rs` (9) | Postgres 17, all services | — |
| `comind-server/tests/http.rs` (3) | Live HTTP server, REST, two rmcp MCP clients plus an outsider; a live request over SSE and MCP | — |
| `comind-server/tests/requests.rs` (5) | Postgres 17, live requests: waiting answers, the approval gate, isolation (service and raw SQL), the event stream, requests from people who left | — |
| `comind/tests/e2e.rs` (4) | Real `comind` binary: CLI, hooks fed Claude Code hook JSON, stdio bridge spawned like Claude Code does, live server and Postgres | The model's decisions: the test calls the tools the hooks and skill direct Claude to call |
| Client and server unit tests (27) | Stop-hook decisions, config, credentials, git, rate limiter, tokens, SSE parsing, watch output | — |

Running the same scenario inside real Claude Code sessions (which uses model
API credits) is described in [docs/WORKFLOWS.md](docs/WORKFLOWS.md#verify-with-real-claude-code).

## Where things live

| Path | What to change there |
|---|---|
| `crates/comind-core` | Wire types, validation, secret redaction, search keywords, untrusted-content formatting |
| `crates/comind-server` | REST and MCP endpoints, auth, services, rate limits |
| `crates/comind` | The client: CLI commands, Claude Code hooks, local MCP bridge |
| `migrations/` | SQL schema and row-level security policies |
| `plugin/` | Plugin manifest, hooks, the `team-context` skill, `/comind:*` commands |
| `docs/` | Architecture, deployment, workflows, security, troubleshooting |

## Guidelines

- **Keep pull requests small and focused**, one change per PR, with tests.
  Bug fixes should include a test that fails without the fix.
- **Database changes go in a new migration file.** Never edit a migration that
  has shipped; add `migrations/000N_name.sql` and list it in
  `crates/comind-server/src/db.rs`. Every table needs RLS policies, and
  `crates/comind-server/tests/rls.rs` should prove the isolation with raw SQL.
- **Keep the wire format compatible.** Released clients stay in use for a long
  time: add fields rather than rename or remove them, and give new enum values
  a fallback (see `AskStatus::Unknown`).
- **Never weaken the safety rails** (redaction, untrusted-content wrapping,
  `COMIND_SHARE=off`, review mode) without discussing it in an issue first.
- **Update the docs** when behaviour changes: README, the relevant file in
  `docs/`, the skill if Claude should act differently, and `CHANGELOG.md`.
- **Commit messages** follow [Conventional Commits](https://www.conventionalcommits.org/)
  (`feat:`, `fix:`, `docs:`, `test:`, `chore:`), with a body that explains why.

## License

By contributing, you agree that your contributions are licensed under the
[MIT License](LICENSE).
