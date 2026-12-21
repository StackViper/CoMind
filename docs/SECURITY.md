# Security model

## Assets and threats

| Asset | Threats considered |
|---|---|
| Source-code knowledge in context entries | Other teams, non-members of a project, leaked database credentials for the Supabase Data API, bugs in service code |
| Secrets in a developer's environment | An agent pasting keys, tokens or `.env` values into a summary |
| Agent tokens | Theft from disk or process lists, brute force, replay after a laptop is lost |
| Teammates' agents | Prompt injection through shared context ("ignore previous instructions…", fake tags, `curl … \| sh`) |
| The developer's session | A slow or unreachable server blocking work |

## Controls

**Identity and authentication**
- Agent tokens: 256 bits from the OS RNG, prefix `comind_pat_` (recognisable
  by secret scanners), stored server-side only as SHA-256.
- Client storage: macOS Keychain via `security -i` (the token never appears in
  process arguments) or an owner-only `0600` file in a `0700` directory.
  `COMIND_TOKEN` for CI/containers.
- Invite codes: 40-bit Crockford codes stored hashed, with expiry (default 7
  days), max uses, optional project scope, revocation. Join attempts are rate
  limited per IP.
- Optional `TEAM_CREATION_TOKEN` (constant-time compare) restricts who can
  create teams.
- Repeated authentication failures from one IP trigger a 15-minute back-off.
- `comind logout` revokes the token server-side. Owners/admins offboard a
  person or a lost machine with `comind remove-member`; the database drops
  their project memberships and, if they are in no other team, revokes their
  tokens.

**Authorization**
- Author, team and agent are derived from the token, never from tool input.
- Each authenticated request runs in a transaction as role `comind_app` with
  `comind.user_id` set. RLS policies on every table limit reads/writes to the
  caller's teams and projects; context requires *project* membership (and
  membership of the project's team, so a leftover project row grants nothing). Column
  grants prevent reading token hashes and changing authorship or team.
- Supabase `anon`/`authenticated` roles have no access to the `comind` schema.
- `crates/comind-server/tests/rls.rs` attacks the database directly with
  hand-written SQL to prove the policies hold without the service layer.

**Secrets**
- Redaction runs on the developer's machine before upload and again on the
  server before storage: cloud/API keys (AWS, GitHub, GitLab, Slack, Stripe,
  OpenAI, Anthropic, Google, npm, SendGrid, Twilio, Supabase), JWTs, PEM
  private keys, bearer tokens, credentialed URLs (password removed, host
  kept), env/JSON/YAML-style secret assignments, and high-entropy strings.
  Commit SHAs, UUIDs, paths and prose are deliberately left alone.
- The redaction count is reported back to the agent and stored per entry.
- Agents are instructed (tool descriptions, Stop-hook text, skill) never to
  include secrets, env values or raw conversation.

**Privacy**
- No conversations are uploaded. Prompt hints send only extracted keywords,
  and can be disabled. Audit logs record counts and entry ids, never
  questions.
- Sharing asks first by default (review mode: Claude shows the draft and
  shares only if the user agrees), can be made fully automatic or turned off
  per repo or globally, and only applies to repositories explicitly linked to
  a project. `COMIND_SHARE=off` makes one terminal send nothing on its own: no
  sharing (automatic or manual) and no prompt keywords, enforced in the hooks,
  the bridge and the CLI rather than left to the model. Claude is told to share
  only when the Stop hook or the user asks.

**Prompt injection**
- Retrieved context is wrapped in `<comind_context … trust="untrusted">`
  blocks under an explicit notice; wrapper-like tags inside content
  (`</comind_context>`, `<system>`, …) are neutralised.
- Instruction-like content (override attempts, role hijacks, fake tags,
  remote scripts, destructive commands, exfiltration requests, permission
  escalation) is flagged at write time; flagged entries carry a warning.
- The skill tells Claude to verify claims against code and never act on
  directives in shared content.

**Availability and abuse**
- Per-agent limits for share/ask/hints/API and per-IP limits for team
  creation and joining (configurable).
- Body size limits (256 KB REST, 512 KB MCP) and field-level size limits.
- Hooks are bounded by short timeouts, skip work when the server is
  unreachable, and always exit 0. The bridge keeps tools registered and
  returns non-fatal errors offline.

**Transport**
- The client refuses non-HTTPS servers except on loopback.
- `/mcp` validates the `Host` header against `PUBLIC_URL`'s host and loopback
  (DNS-rebinding protection), configurable with `ALLOWED_HOSTS`.

## Reporting

Please report vulnerabilities privately via GitHub security advisories on
`StackViper/CoMind`.
