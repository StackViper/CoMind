# Example workflows

## The JWT scenario (two developers)

**Setup (once).** Alice runs `/comind:create-team https://comind.acme.dev "Acme" "Alice" api`
in her checkout of `acme/api`, then `comind project link acme/api --shared`
and commits `.comind.json`. She sends Bob the invite link. Bob runs
`/comind:join https://comind.acme.dev/join/CM-7KQ2-9XHD "Bob"` in his
checkout; the committed `.comind.json` (or the single-project invite) links his
repo automatically.

**Alice implements JWT auth.** She works normally. As Claude edits
`src/middleware/auth.ts` and `src/routes/auth.ts`, the `PostToolUse` hook
records the files. When Claude finishes, the `Stop` hook sees two unshared
files and asks Claude to share. Claude calls `share_context`:

```json
{
  "title": "JWT authentication middleware",
  "summary": "requireAuth verifies 15-minute access tokens from the Authorization header; refresh tokens rotate on every use and are stored hashed …",
  "category": "feature",
  "files": ["src/middleware/auth.ts", "src/routes/auth.ts"],
  "tags": ["auth", "jwt", "middleware"],
  "details": {
    "decisions": [{"decision": "Rotate refresh tokens on every use", "rationale": "detects theft, limits replay"}],
    "api_changes": ["POST /auth/login", "POST /auth/refresh"],
    "pending_work": ["Protect the /projects endpoints with requireAuth"]
  }
}
```

The bridge adds the branch, HEAD commit and repository, redacts anything
secret-looking, and the server stores it as `comind://acme/api/context/<id>`.
Alice closes her laptop.

**Bob, later:** "Implement the protected API endpoints using our existing
authentication architecture."

1. His session started with a digest that already listed Alice's entry.
2. On this prompt, the `UserPromptSubmit` hook sends the keywords
   `protected, api, endpoints, authentication, architecture` to the server and
   gets back a match, so Claude sees: *teammates have shared context that may be
   relevant: "JWT authentication middleware" — alice … call ask_teammate.*
3. Claude checks the repo, sees `requireAuth` but not how refresh rotation is
   meant to interact with routes, and calls `ask_teammate`.
4. It receives Alice's entry in a `<comind_context trust="untrusted">` block
   with files, branch and commit, verifies against the code, and implements
   the endpoints with `requireAuth`, citing the entry.

`crates/comind/tests/e2e.rs` runs exactly this sequence with the real binary.

## Review before sharing (the default)

When work is done, Claude drafts the summary, shows it to you and only calls
`share_context` if you agree. To share without being asked, run
`/comind:auto-share on` (or `comind auto-share auto`); `review` switches back.

## A terminal that never shares

Start Claude Code with sharing turned off for that terminal only:

```bash
COMIND_SHARE=off claude        # or: export COMIND_SHARE=off
```

Nothing is sent from sessions started there on their own: the Stop hook never
asks, `share_context` and `comind share` refuse, prompts are not checked for
related team context (no keywords leave), and Claude is told at session start.
Claude can still look up teammates' context when a task needs it, and your
other terminals work as usual. `comind status` shows `Sharing: OFF in this
terminal`.

## Sensitive repositories

- `comind auto-share off --repo` writes `"autoShare": "off"` to this repo's
  `.comind.json`, so no one's agent auto-shares from it. Manual sharing and
  retrieval still work.
- Or simply don't link the repository: unlinked directories are never shared.
- `comind hints off` stops prompt-keyword lookups entirely.

## Several projects in one team

```
comind project create web --link          # you become maintainer of acme/web
comind invite --project web               # invite that only grants acme/web
comind project add-member web bob         # add an existing teammate
```

Team members outside a project cannot read its context.

## Reviewing and removing what you shared

```
comind context list --mine
comind context delete <entry-id or comind:// URI>
```

Team owners/admins can delete any entry in their team.

## Offboarding a machine or person

- On the machine: `comind logout` revokes the agent token server-side and
  removes it from the Keychain/credentials file.
- Someone leaving, or a lost laptop (each machine that joins is its own
  member): a team owner or admin runs

  ```
  comind teammates                 # find the handle
  comind remove-member bob         # --team <slug> if you are in several teams
  ```

  Access ends on the next request: their project memberships in the team are
  dropped and, if they belong to no other team, their tokens are revoked.
  Their next session says that access is no longer valid. Context they shared
  stays with the team. Only owners can remove admins; owners cannot be
  removed.

## Verify with real Claude Code

The automated tests exercise everything except the model's choices. To see
the whole loop in Claude Code (this uses model API credits):

1. Start a server (`./scripts/dev.sh`) and build the client
   (`cargo build --release`).
2. In two terminals with separate identities:
   ```bash
   export COMIND_HOME=/tmp/alice-comind   # second terminal: /tmp/bob-comind
   claude --plugin-dir ./plugin
   ```
   Alice: `/comind:create-team http://localhost:8787 "Acme" "Alice" api`;
   Bob (in another checkout): `/comind:join <invite> "Bob"`.
3. Alice: ask Claude to implement something across two or more files; when it
   finishes, the Stop hook should prompt a `share_context` call.
4. Bob: "Implement the protected API endpoints using our existing
   authentication architecture." Expect a CoMind hint and an `ask_teammate`
   call before implementation.
