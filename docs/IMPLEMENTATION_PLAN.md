# Implementation plan

Feasibility was checked against the official Claude Code docs (plugins
reference, hooks, skills, MCP) and the MCP SDKs before writing code.

The first scaffold targeted TypeScript (MCP TypeScript SDK v2). At the
maintainer's request the implementation moved to **Rust** for every
component: the client runs on every teammate's machine and its hooks fire on
every prompt and edit, so a single native binary (no Node/Python runtime,
millisecond startup) suits it better, and the server gains memory safety and a
small container image. Probes then validated the riskiest assumptions in Rust:
`rmcp` Streamable HTTP + bearer auth + principal passed to tools via request
extensions, and PostgreSQL RLS with `SET LOCAL ROLE` blocking cross-user reads
and spoofed inserts.

## Verified platform facts this design relies on

- Plugin layout: `.claude-plugin/plugin.json`, `.mcp.json`, `hooks/hooks.json`,
  `skills/<name>/SKILL.md`, `commands/*.md`; `${CLAUDE_PLUGIN_ROOT}` expands in
  hook commands/args, MCP config and command/skill bodies.
- Plugin MCP tool names: `mcp__plugin_<plugin>_<server>__<tool>`.
- `SessionStart`/`UserPromptSubmit` add context via
  `hookSpecificOutput.additionalContext`; `Stop` blocks with
  `{"decision":"block","reason":…}` and receives `stop_hook_active`;
  `PostToolUse` receives `tool_input.file_path` for Edit/Write.
- Hooks are commands: they cannot invoke MCP tools or the model directly.
- `claude plugin validate [--strict]` checks plugin and marketplace manifests.

## Unsupported / out of scope (documented, not faked)

- A hook cannot generate an LLM summary without a model turn.
- No live messaging to another developer's active session.
- No frontend dashboard.

## Phases and acceptance criteria

| # | Phase | Acceptance criteria |
|---|---|---|
| 0 | Research, architecture, plan | Architecture, plan and status docs committed |
| 1 | `comind-core` | Shared types with JSON Schema; validation; redaction catches cloud/API keys, JWTs, private keys, credentialed URLs, env-style assignments, bearer tokens and high-entropy strings without flagging SHAs, UUIDs, paths or prose; safe tsquery groups; untrusted formatting neutralises tag break-outs. Unit tests pass. |
| 2 | Database | Migration creates schema, role, tables, FKs, indexes, triggers, RLS policies and column grants; runner is idempotent; RLS tests prove outsiders and non-members cannot read or write with hand-written SQL. |
| 3 | Services | Team bootstrap, invites (expiry, uses, scope), multi-team join, projects/membership, share create/update/duplicate, search with found/partial/not_found and teammate filters, hints, digest, teammates, audit. Tests pass on Postgres 17. |
| 4 | HTTP + MCP | REST with auth, validation and rate limits; `/mcp` serves the three tools; real-HTTP test with two independently authenticated MCP clients and an outsider. |
| 5 | Client | Config and credential storage (Keychain / 0600 file), project resolution, CLI, hooks, stdio bridge with offline-safe behaviour. Tests pass. |
| 6 | Plugin | Manifest, marketplace, `.mcp.json`, hooks, skill, commands, launcher with checksum-verified download; `claude plugin validate --strict` passes. |
| 7 | End-to-end | `crates/comind/tests/e2e.rs` runs the JWT acceptance scenario with the real binary, hooks and stdio bridge. |
| 8 | Deploy + docs | Dockerfile, `railway.json`, docker-compose, CI and release workflows; README, deployment, troubleshooting, workflows, security, status. |

Each phase ended with `cargo test --workspace` and `cargo clippy -D warnings`
green before moving on.
