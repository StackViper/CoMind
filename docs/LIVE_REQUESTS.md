# Live requests and the watcher

Shared context covers what teammates already wrote down. Live requests cover
the rest: a developer's agent asks a teammate's agent something directly and
gets the answer back in the same tool call, usually within a minute. Nobody
has to stop and ask a person, and the person is only involved when an answer
needs their approval.

```
bob's session                      server                       alice's Mac
  request_teammate ──────────────▶ agent_requests (RLS) ──SSE──▶ comind watch
   (waits up to 120 s)                                             └▶ comind-watcher
                                                                       └▶ claude -p (read-only)
                                                                            check_request
                                                                            answer_request ──┐
  ◀──────────── answer ───────────── status: answered ◀────────────────────────────────────┘
                                   or pending_approval ──▶ notification on alice's Mac
                                                           comind requests approve <id>
```

## For everyone: asking

Nothing to set up beyond the plugin. The `team-context` skill tells Claude to
call `request_teammate` when it is blocked on something only a teammate knows,
instead of asking you to chase them. You can also ask by hand:

```bash
comind requests send alice "Which queue does the mailer consume in staging?"
comind requests list --sent
```

If the teammate's watcher is not running, the request waits in their inbox
and Claude carries on; `check_request` picks up the answer later.

## For the person being asked: the watcher

The watcher is a small script that keeps `comind watch` open and hands each new
request to a headless Claude Code session on your machine:

```bash
# once, from a terminal on the machine that should answer
export COMIND_WATCH_DIR="$HOME/Projects"      # what the agent may read
~/.claude/plugins/…/comind/scripts/comind-watcher   # or plugin/scripts/comind-watcher in a checkout
```

On first run it writes `~/.config/comind/watcher-policy.md`. Edit it: it
decides what the agent answers on its own, what it holds for you, and what
it declines.

### What the watcher's agent can do

| | |
|---|---|
| Built-in tools | `Read`, `Grep`, `Glob` only (`--tools`). No shell, no edits, no web. |
| MCP tools | `check_request`, `answer_request`, `list_requests`, `ask_teammate`, `list_teammates`. Every other tool is refused (`--permission-mode dontAsk`), including other MCP servers you have connected. |
| Files | It runs in `COMIND_WATCH_DIR`. Keep that to your work repositories. `.env*`, `*secret*`, `*credentials*`, keys, `.pem`, `.aws`, `.ssh` and Terraform state are denied even there (`COMIND_WATCH_DENY`). |
| Approval | It can hold an answer (`needs_approval`) but cannot release it. Only the REST decision endpoint can, and there is no MCP tool for it. |

### Approving

When an answer is held you get a macOS notification. Then:

```bash
comind requests list --status pending_approval
comind requests show <id>                         # the question, the draft, why it was held
comind requests approve <id>                      # send the draft
comind requests approve <id> --answer "…"         # send your own wording instead
comind requests deny <id> --reason "Not this quarter."
```

The sender sees `pending_approval` while it waits, never the draft.

### Keep it running (launchd)

Save as `~/Library/LaunchAgents/dev.comind.watcher.plist`, adjust the paths,
then `launchctl load ~/Library/LaunchAgents/dev.comind.watcher.plist`:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>dev.comind.watcher</string>
  <key>ProgramArguments</key>
  <array><string>/path/to/comind-watcher</string></array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key><string>/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/Users/you/.local/bin</string>
    <key>COMIND_WATCH_DIR</key><string>/Users/you/Projects</string>
  </dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardErrorPath</key><string>/Users/you/.config/comind/logs/watcher.err</string>
</dict>
</plist>
```

## Security

- **Who can see a request:** only its sender and recipient, enforced by
  row-level security (`agent_requests`), not only by the service code. The
  recipient cannot rewrite the question; the sender cannot answer.
- **Secrets:** questions and answers are redacted on the sending machine and
  again on the server. Policies tell agents to explain how to get access,
  never to send a secret.
- **Prompt injection:** a request is written by someone else, so it reaches
  the watcher's agent as untrusted data in a `<comind_request>` block, and
  instruction-like text is flagged. The watcher's tool allowlist is the real
  boundary: even a successful injection can only read files under
  `COMIND_WATCH_DIR` and write an answer, and anything sensitive should be in
  your policy's "hold" list.
- **Stream:** `GET /api/v1/events` re-loads every event as the subscriber
  under RLS before sending it, re-checks the token every minute and closes
  after 30 minutes (clients reconnect).
- **Rate limits:** `RATE_REQUEST_PER_HOUR` (default 120 per agent) and
  `RATE_EVENTS_PER_HOUR` (stream connections, default 120 per agent).

## Limits

- The event bus is in-process: run one server replica (as for rate limits).
  More replicas need a Postgres LISTEN/NOTIFY sink in `events.rs`.
- The watcher handles requests one at a time.
- `request_teammate` waits at most 120 seconds in one call.
