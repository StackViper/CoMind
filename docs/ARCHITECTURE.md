# CoMind architecture

CoMind is a context-sharing layer for AI coding agents. A developer's agent
publishes concise, structured summaries of completed work; teammates' agents
retrieve them later when they hit a gap in local knowledge. Claude Code is the
first integration.

> **Asynchronous, not live.** CoMind is a shared, searchable notebook of
> project context. `ask_teammate` searches what a teammate's agent *already
> published*; it never messages a running Claude Code session, and the
> teammate does not need to be online. Live agent-to-agent messaging is a
> future extension (see "Extension points").

## Components

```
 Developer A's machine                         Developer B's machine
 ┌──────────────────────────────┐              ┌──────────────────────────────┐
 │ Claude Code                  │              │ Claude Code                  │
 │  ├─ comind plugin            │              │  ├─ comind plugin            │
 │  │   ├─ hooks ──────┐        │              │  │   ├─ hooks ──────┐        │
 │  │   ├─ skill       │ REST   │              │  │   ├─ skill       │ REST   │
 │  │   ├─ commands    │        │              │  │   ├─ commands    │        │
 │  │   └─ stdio MCP bridge ─┐  │              │  │   └─ stdio MCP bridge ─┐  │
 └──────────────────────│───│──┘              └──────────────────────│───│──┘
                        │   │ MCP (Streamable HTTP, Bearer token)    │   │
                        ▼   ▼                                        ▼   ▼
                 ┌──────────────────────────────────────────────────────────┐
                 │ CoMind server (Node, Railway)                            │
                 │  /mcp      MCP tools: share_context, ask_teammate,       │
                 │            list_teammates                                │
                 │  /api/v1   teams, invites, projects, digest, hints       │
                 │  services → per-request transaction as role comind_app  │
                 └──────────────────────────────┬───────────────────────────┘
                                                ▼
                               PostgreSQL (Supabase) — schema `comind`,
                               row-level security, full-text search
```

### 1. Central server (`packages/server`)

- **Express 5 + MCP TypeScript SDK v2** (`@modelcontextprotocol/server`,
  `createMcpHandler`, `toNodeHandler`). Stateless Streamable HTTP: a fresh
  `McpServer` is built per request with the authenticated principal bound in,
  so any number of instances can run behind a load balancer. Both the
  2026-07-28 protocol and 2025-era clients are served.
- **Authentication**: opaque bearer tokens (`comind_pat_…`, 256-bit random).
  Only SHA-256 hashes are stored. A token identifies one *agent registration*
  belonging to one user. Team and author identity are always derived from the
  token, never from tool input.
- **Authorization, two layers**:
  1. Service code resolves every project reference against the caller's
     memberships.
  2. Every authenticated query runs inside a transaction that executes
     `SET LOCAL ROLE comind_app` and sets `comind.user_id`. Row-level security
     policies on every table enforce team/project isolation in the database,
     so a bug in service code still cannot leak another team's data.
- **Search**: PostgreSQL full-text search (`tsvector` + GIN, weighted title >
  tags > summary > details > file paths). The question is reduced to
  keywords; each keyword (plus a small synonym set) becomes a prefix group, the
  groups are OR-ed, and results are ranked by `ts_rank_cd` and by how many
  keyword groups matched. No embeddings are needed for the MVP; the
  `SearchProvider` interface lets vector search slot in later.
- **Safety**: zod validation and size limits on every input, server-side secret
  redaction, prompt-injection heuristics that flag suspicious entries,
  per-agent and per-IP rate limiting, and an audit log row for every
  share/update/retrieval/membership change.

### 2. Claude Code plugin (`plugin/`, built from `packages/client`)

| Piece | Mechanism (documented Claude Code feature) | Purpose |
|---|---|---|
| `.mcp.json` | stdio MCP server `node ${CLAUDE_PLUGIN_ROOT}/dist/bridge.mjs` | Exposes the three tools to Claude |
| `hooks/hooks.json` → `SessionStart` | `hookSpecificOutput.additionalContext` | Tells Claude it is connected, who the teammates are, and lists recent shared titles (as untrusted data) |
| `UserPromptSubmit` | `additionalContext` | Extracts keywords **locally** and asks `/api/v1/hints` whether any shared context matches; if so, nudges Claude to call `ask_teammate` |
| `PostToolUse` (`Edit\|Write\|MultiEdit\|NotebookEdit`, share tool) | stdin `tool_input.file_path` | Records which files the session changed, and when context was shared |
| `Stop` | `{"decision":"block","reason":…}` | When meaningful work happened since the last share, asks Claude to publish a structured summary (or, in review mode, to show a draft to the user first) |
| `skills/team-context` | Model-invoked skill | The retrieval procedure: inspect repo → identify gap → ask → verify → continue |
| `commands/*.md` | `/comind:<name>` | Optional manual commands (join, share, ask, status, auto-share…) |

**Why a local stdio bridge instead of pointing Claude Code at the HTTPS URL
directly?** The bridge:

- reads the token from the OS keychain (or a `0600` file) without putting it in
  any config file;
- keeps the tools registered when the server is unreachable and turns network
  failures into short, non-fatal tool results (an HTTP MCP server that fails at
  startup disappears for the whole session);
- redacts secrets on the developer's machine *before* anything is uploaded
  (the server redacts again);
- fills in project, git branch, HEAD commit and repository automatically.

The remote `/mcp` endpoint is still a standard MCP server: Cursor, Codex or any
MCP client can connect to it directly with a bearer header (see README).

### 3. Automatic sharing flow

1. `PostToolUse` appends each edited file to a per-session state file in
   `~/.config/comind/sessions/`.
2. When Claude finishes a turn, the `Stop` hook checks: auto-share enabled,
   repo linked to a project, at least `minFilesForShare` (default 2) new files
   or a new commit since the last share, cooldown elapsed (default 15 min),
   and the server answers `/health` within 1.5 s.
3. If all pass, it blocks the stop once with instructions to call
   `share_context` with a structured summary (or skip if the work was trivial).
   Claude writes the summary itself, so no extra API keys or LLM calls are
   needed. `stop_hook_active` plus the hook's own state guarantee it never
   loops.
4. The bridge redacts secrets, fills git metadata and calls the server.
5. The server redacts again, flags instruction-like content, and de-duplicates:
   identical content → `duplicate` (no new row); same author + project + title
   → `updated` (version bump, files/commits/tags merged); otherwise `created`.

### 4. Automatic retrieval flow

1. `SessionStart` injects teammates and recent titles.
2. `UserPromptSubmit` sends only extracted keywords (never the raw prompt) to
   `/api/v1/hints`; if matches exist, Claude is told which entries look
   relevant.
3. The `team-context` skill tells Claude to check the local repo first, then
   call `ask_teammate` with a specific question, at most ~3 times per task.
4. Results come back wrapped in `<comind_context trust="untrusted">` blocks
   with author, timestamps, entry URI, files, branch and commits. Claude is
   instructed to treat them as reference data and verify against code.
5. If nothing relevant exists the tool says so explicitly (`status:
   "not_found"`), and the skill forbids inventing an answer.

## Data model (schema `comind`)

| Table | Notes |
|---|---|
| `users` | Display name, optional email |
| `teams` | Name, unique slug |
| `team_members` | Role `owner/admin/member`, per-team unique handle |
| `projects` | Belong to a team; slug unique per team |
| `project_members` | Role `maintainer/member`; read access to context requires membership |
| `agents` | Agent registration per user + client; token hash, last seen, revoked |
| `invite_codes` | Hashed code, team, optional project list, max uses, expiry |
| `context_entries` | Structured context, content hash, title key, version, redaction count, injection flag, `tsvector` |
| `audit_logs` | Actor, agent, action, target, metadata (no raw prompts or secrets) |

All tables have RLS enabled. Policies apply to role `comind_app`; Supabase's
`anon`/`authenticated` roles have no access to the schema at all, so the
Supabase Data API cannot reach CoMind data even with a leaked anon key.

## Known limitations of the MVP

- Hooks cannot call MCP tools directly; automatic sharing works by asking
  Claude (via the documented Stop-hook `block` decision) to call
  `share_context`. This costs one extra short model turn when it fires.
- Model-invoked skills are a strong hint, not a guarantee; the
  `UserPromptSubmit` hint makes retrieval reliable in practice but Claude can
  still decide a query is unnecessary.
- Rate limits are in-memory per instance (fine for one Railway instance; use a
  shared store when scaling out).
- One CoMind identity per machine profile (`COMIND_HOME`); multi-team works
  through one user with several memberships.
- Full-text search is keyword-based: paraphrases with no shared vocabulary may
  be missed. Vector search is the planned upgrade.

## Extension points (designed for, not implemented)

| Future feature | Hook in the current design |
|---|---|
| Vector / semantic search | `SearchProvider` interface in `packages/server/src/search` |
| Real-time notifications, WebSockets | `ContextEventSink` interface; services emit `context.created/updated` events (no-op today) |
| Live agent-to-agent messaging, task delegation, A2A | New MCP tools + message tables; agent registrations already carry `client_type` and `last_seen_at` |
| Codex, Cursor, Gemini CLI | Remote `/mcp` is client-agnostic; `client_type` enum; the CLI/bridge are not Claude-specific |
| Web dashboard | REST API already exposes teams, projects, context listing |
| Knowledge graph | `context_entries` keep files, commits, tags and author links for later edge extraction |
| Self-hosted enterprise | Plain Postgres works (no Supabase-only features); Docker image provided |
