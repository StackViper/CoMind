# Implementation plan

Feasibility was checked against the official Claude Code docs (plugins
reference, hooks, skills, MCP) and the MCP TypeScript SDK v2 before writing
code. Two probes confirmed the riskiest assumptions: (1) SDK v2
`createMcpHandler` + bearer auth + `StreamableHTTPClientTransport` round-trip,
and (2) PostgreSQL RLS with `SET LOCAL ROLE` blocks cross-user reads and
spoofed inserts (tested on PGlite, re-tested on real Postgres).

## Verified platform facts this design relies on

- Plugin layout: `.claude-plugin/plugin.json`, `.mcp.json`, `hooks/hooks.json`,
  `skills/<name>/SKILL.md`, `commands/*.md`; `${CLAUDE_PLUGIN_ROOT}` expands in
  hook commands, MCP config and command/skill bodies.
- Plugin MCP tool names are `mcp__plugin_<plugin>_<server>__<tool>`.
- `SessionStart` / `UserPromptSubmit` can add context via
  `hookSpecificOutput.additionalContext`; `Stop` can block with
  `{"decision":"block","reason":…}`; `PostToolUse` receives
  `tool_input.file_path` for Edit/Write.
- Hooks are shell commands: they cannot invoke MCP tools or the model
  themselves. Automatic sharing therefore asks Claude to call the tool.

## Unsupported / out of scope (documented, not faked)

- A hook cannot silently generate an LLM summary without a model turn.
- No live messaging to another developer's active session.
- No frontend dashboard.

## Phases and acceptance criteria

| # | Phase | Acceptance criteria |
|---|---|---|
| 0 | Research, architecture, plan | `ARCHITECTURE.md`, this plan, status doc committed |
| 1 | `@comind/core` | Zod schemas for all tool/REST payloads; secret redaction catches AWS/GitHub/Slack/Stripe/OpenAI/Anthropic/Google keys, JWTs, private keys, credentialed URLs, `*_SECRET=` assignments, high-entropy strings, without flagging commit SHAs or file paths; keyword extraction produces safe tsquery groups; untrusted formatting neutralises delimiter break-outs. Unit tests pass. |
| 2 | Database | Migration creates schema, role, tables, FKs, indexes, triggers, RLS policies; runner is idempotent; RLS tests prove a non-member cannot read or write another team's/project's rows even with hand-written SQL. Runs on PGlite (tests) and Postgres 17 (Docker). |
| 3 | Services | Create team, join via invite (expiry, max uses, revocation), projects, membership, share with create/update/duplicate semantics, FTS search with `found/partial/not_found`, teammates, digest, hints, audit rows. Tests pass. |
| 4 | HTTP + MCP | REST endpoints with auth, validation, rate limits; `/mcp` serves the three tools; real-HTTP tests with two independently authenticated MCP clients plus an outsider. |
| 5 | Client | Config + credential storage (keychain on macOS, `0600` file fallback), project resolution, CLI commands, hooks (session-start, user-prompt, post-tool-use, stop), stdio bridge with offline-safe behaviour. Tests pass. |
| 6 | Plugin | Manifest, marketplace, `.mcp.json`, hooks, skill, commands; bundles built into `plugin/dist`; `claude plugin validate` passes. |
| 7 | End-to-end | `scripts/e2e.mjs` runs the JWT acceptance scenario with the built plugin bundles over stdio and real HTTP (see README §Acceptance). |
| 8 | Deploy + docs | Dockerfile, `railway.json`, docker-compose for local Postgres; README, troubleshooting, workflows, status doc. |

Each phase ends with `pnpm test` (and `pnpm typecheck`) green before moving on.
