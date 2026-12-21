# CoMind architecture

CoMind is a context-sharing layer for AI coding agents. A developer's agent
publishes concise, structured summaries of completed work; teammates' agents
retrieve them later when they hit a gap in local knowledge. Claude Code is the
first integration.

> **Two modes.** `ask_teammate` searches a shared notebook of what
> teammates' agents *already published*; it messages nobody and works while
> they are offline. `request_teammate` asks a teammate's agent *live*: the
> request is pushed over Server-Sent Events to their watcher, which answers,
> holds the answer for its owner's approval, or declines. See
> [LIVE_REQUESTS.md](LIVE_REQUESTS.md).

## Components

```
 Developer A's machine                         Developer B's machine
 ┌──────────────────────────────┐              ┌──────────────────────────────┐
 │ Claude Code                  │              │ Claude Code                  │
 │  └─ comind plugin            │              │  └─ comind plugin            │
 │      ├─ hooks ───────┐ REST  │              │      ├─ hooks ───────┐ REST  │
 │      ├─ skill        │       │              │      ├─ skill        │       │
 │      ├─ commands     │       │              │      ├─ commands     │       │
 │      └─ stdio bridge ┼──┐    │              │      └─ stdio bridge ┼──┐    │
 └──────────────────────│──│────┘              └──────────────────────│──│────┘
      (one `comind` binary) │ MCP over HTTPS, Bearer token              │  │
                        ▼  ▼                                         ▼  ▼
                 ┌──────────────────────────────────────────────────────────┐
                 │ comind-server (Rust: axum + rmcp), e.g. on Railway       │
                 │  /mcp     share_context · ask_teammate · list_teammates  │
                 │           request_teammate · check_request ·             │
                 │           answer_request · list_requests                 │
                 │  /api/v1/events  SSE stream (requests, shared context)   │
                 │  /api/v1  teams, join, invites, projects, digest, hints, │
                 │           ask/share (CLI), context, members, logout      │
                 │  services → transaction as role comind_app (RLS)         │
                 └──────────────────────────────┬───────────────────────────┘
                                                ▼
                               PostgreSQL (Supabase) — schema `comind`,
                               row-level security, full-text search
```

### Crates

| Crate | Role |
|---|---|
| `comind-core` | Wire types (with JSON Schema for MCP tools), validation, secret redaction, keyword → tsquery planning, untrusted-content formatting. Shared by both sides. |
| `comind-server` | axum HTTP server, rmcp Streamable HTTP MCP endpoint, sqlx/Postgres, auth, rate limits, services. |
| `comind` | One client binary: CLI, Claude Code hook handler, stdio MCP bridge. |

### 1. Central server

- **Stack**: Rust, axum 0.8, the official MCP Rust SDK (`rmcp`) in stateless
  Streamable HTTP mode (a fresh handler per request, no session affinity), and
  sqlx with PostgreSQL. Serves 2026-07-28 and 2025-era MCP clients.
- **Authentication**: opaque bearer tokens (`comind_pat_…`, 256-bit random).
  Only SHA-256 hashes are stored. A token identifies one *agent registration*
  owned by one user. Author and team are always derived from the token, never
  from tool input.
- **Authorization, two layers**:
  1. Service code resolves every project reference against the caller's
     memberships and checks roles.
  2. Every authenticated query runs inside a transaction that executes
     `SET LOCAL ROLE comind_app` and sets `comind.user_id`. RLS policies on
     every table (backed by `SECURITY DEFINER` membership helpers) enforce
     team/project isolation in the database, and column grants hide token
     hashes and stop authorship or team columns from being rewritten. A bug
     in service code still cannot leak another team's data; tests prove this
     with hand-written SQL.
- **Search**: PostgreSQL full-text search. A trigger maintains a weighted
  `tsvector` (title + tags > summary > structured details > file paths). A
  question is reduced to keywords; each keyword plus a small synonym set
  becomes a prefix group (`(authentication:* | auth:* | login:*)`); groups are
  OR-ed, and results are ordered by how many groups matched, then
  `ts_rank_cd`, then recency. Results are labelled `found`, `partial` (weak
  match) or `not_found`. A question with no topic, made only of a teammate's
  name and words like "shared" or "latest" ("what has Alice shared?"),
  returns that teammate's newest entries labelled `recent`; the prompt hint
  does the same, so naming a teammate is enough. No embeddings are required;
  `services::search` is the seam for vector search later.
- **Safety**: input validation and size limits, server-side secret redaction,
  prompt-injection heuristics that flag entries, per-agent and per-IP rate
  limits (plus back-off after repeated auth failures), and an audit row for
  every share/update/duplicate/retrieval/hint/membership change. Audit rows
  never contain the question text.

### 2. Claude Code plugin

All plugin entry points run the same `comind` binary through
`plugin/scripts/comind`, a launcher that finds a local build or downloads the
release for the platform and verifies its SHA-256.

| Piece | Documented mechanism | Purpose |
|---|---|---|
| `.mcp.json` | stdio MCP server `scripts/comind bridge` | Exposes `share_context`, `ask_teammate`, `list_teammates` |
| `SessionStart` hook | `hookSpecificOutput.additionalContext` | Connected project, teammates, recent shared titles (as untrusted data), or a setup/link hint |
| `UserPromptSubmit` hook | `additionalContext` | Extracts keywords locally, asks `/api/v1/hints`, and if teammates' entries match, tells Claude to call `ask_teammate` |
| `PostToolUse` hook (`Edit\|Write\|MultiEdit\|NotebookEdit`, share tool) | stdin `tool_input.file_path` | Records files edited this session and completed shares |
| `Stop` hook | `{"decision":"block","reason":…}` | After meaningful unshared work, asks Claude once to call `share_context` (or to draft for user review) |
| `skills/team-context` | model-invoked skill | Retrieval and sharing procedure, limits, security rules |
| `commands/*.md` | `/comind:<name>` | Optional manual commands |

**Why a local stdio bridge instead of pointing Claude Code at the HTTPS URL?**
The bridge reads the token from the OS keychain (or a `0600` file) without
putting it in any config file; stays registered when the server is down and
turns failures into short, non-fatal tool results (an HTTP MCP server that
fails at startup disappears for the whole session); redacts secrets on the
developer's machine before upload; and fills in project, branch, HEAD commit
and repository. The remote `/mcp` endpoint remains a standard MCP server that
any MCP client can use directly with a bearer header.

### 3. Automatic sharing flow

1. `PostToolUse` appends each edited file to a per-session state file in
   `~/.config/comind/sessions/`.
2. When Claude finishes a turn, the `Stop` hook checks that auto-share is on
   for this repo, the repo is linked to a project, at least
   `min_files_for_share` (default 2) unhandled files or a new commit exist,
   the cooldown (default 15 min) has passed, and `/health` answers within
   1.5 s.
3. If so, it blocks the stop once with instructions to draft a structured
   summary, show it to the user and call `share_context` only if they agree
   (review mode, the default), or in `auto` mode to call `share_context`
   directly; trivial work is skipped either way. Claude writes the
   summary itself, so no extra model API keys are needed. `stop_hook_active`
   plus the hook's own per-session state guarantee it never loops.
4. The bridge validates, redacts, adds git metadata and forwards the call.
5. The server redacts again, flags instruction-like content and de-duplicates:
   identical content → `duplicate`; same author + project + title within 30
   days → `updated` (version bump, files/commits/tags merged); else `created`.

### 4. Automatic retrieval flow

1. `SessionStart` injects teammates and recent titles.
2. `UserPromptSubmit` sends only extracted keywords (never the raw prompt);
   matches produce a hint naming the relevant entries.
3. The `team-context` skill has Claude check the local repo first, ask one
   specific question, verify against code, and cite the entry URI.
4. Results arrive in `<comind_context … trust="untrusted">` blocks with
   author, timestamps, URI, files, branch, commits and repository; wrapper tags
   inside content are neutralised.
5. With nothing relevant, the tool says so explicitly and the skill forbids
   inventing an answer.

## Data model (schema `comind`)

| Table | Notes |
|---|---|
| `users` | Display name, optional email |
| `teams` | Name, unique slug |
| `team_members` | Role `owner/admin/member`, per-team unique handle. Owners/admins remove members, only owners remove admins; removal drops the person's project memberships in that team and, if they are in no other team, revokes their agents |
| `projects` | Belong to a team; slug unique per team |
| `project_members` | Role `maintainer/member`; reading or writing context requires membership of the project *and* its team |
| `agents` | One per agent install: token hash and prefix, client type, last seen, revoked |
| `invite_codes` | Hashed code, team, project scope, role, max uses, expiry, revocation |
| `context_entries` | Structured context, content hash, title key, version, redaction count, injection flags, `tsvector`, soft delete |
| `agent_requests` | Live requests: team, optional project, sender, recipient, question, context, status (`open`, `pending_approval`, `answered`, `declined`), held draft, answer, flags. Visible only to sender and recipient; only the recipient updates, and only answer-side columns |
| `audit_logs` | Actor, agent, action, target, metadata |

`anon`/`authenticated` (Supabase Data API roles) get no access to the schema.
Migrations are tracked in `comind.schema_migrations` and applied on startup
under an advisory lock.

## Known limitations of the MVP

- Hooks cannot call MCP tools or the model; automatic sharing works by asking
  Claude (Stop-hook `block`) to call `share_context`. This costs one extra short
  model turn when it fires.
- A model-invoked skill is a strong hint, not a guarantee. The prompt hint
  makes retrieval reliable in practice, but Claude may still judge a lookup
  unnecessary.
- Keyword search misses paraphrases with no shared vocabulary; vector search is
  the planned upgrade.
- Rate limits are in-memory per instance (fine for one Railway replica).
- One CoMind server per client config (`COMIND_HOME`); multiple teams on that
  server share one identity.
- Each machine that joins becomes its own member (the schema allows several
  agents per user, but there is no "add this machine to my account" flow yet).
  A lost machine is offboarded with `comind remove-member`.

## Extension points (designed for, not implemented)

| Future feature | Seam in the current design |
|---|---|
| Vector / semantic search, hybrid ranking | `services::search` (`SearchQuery` → `SearchHit`) |
| Real-time notifications across replicas | `events::ContextEventSink`: today `BroadcastSink` (in-process) feeds `GET /api/v1/events`; a LISTEN/NOTIFY sink would serve several replicas |
| Task delegation (an agent doing work, not only answering) | `agent_requests` plus the watcher; would need a write-capable, sandboxed worker and its own approval step |
| Codex, Cursor, Gemini CLI | Remote `/mcp` is client-agnostic; `client_type` enum; `comind headers` for headers helpers |
| Web dashboard | REST API already covers teams, projects, context review |
| Team knowledge graph | Entries keep files, commits, tags and author links |
| Self-hosted enterprise | Plain PostgreSQL ≥ 14 works; Docker image provided |
