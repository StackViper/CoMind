# Troubleshooting

Start with `comind doctor` (or `/comind:status`). Hook errors are logged to
`~/.config/comind/logs/hooks.log` (or `$COMIND_HOME/logs/hooks.log`); hooks
never surface errors in the session.

| Symptom | Likely cause → fix |
|---|---|
| `/comind:*` commands or tools missing | Plugin not installed/enabled: `/plugin`, then install `comind@comind`; restart the session or `/reload-plugins`. |
| `comind: download failed …` / MCP server `comind` failed | No release for this version yet, or offline. Install the binary: `cargo install --git https://github.com/StackViper/CoMind comind`, or set `COMIND_BIN=/path/to/comind`. |
| Tool says "not connected to a team" | Run `/comind:join <invite-link> <name>` or `/comind:create-team`. Works mid-session. |
| "This repository is not linked" / nothing gets shared | Run `/comind:link <project>` (or `comind link team/project --shared` and commit `.comind.json`). Unlinked repos are never shared by design. |
| "refusing plain http://" | Use the server's `https://` URL. Plain HTTP is only allowed for `localhost`; `COMIND_ALLOW_INSECURE=1` for throwaway test setups. |
| "invite code is invalid, expired or used up" | Ask an owner/admin for a fresh one: `comind invite --project <slug>`. |
| "you are not a member of project …" | A team admin, the project maintainer or its creator runs `comind project add-member <project> <your-handle>`. |
| "token was rejected" / 401 / "access is no longer valid" | Token revoked (logout), you were removed from the team, or the server database was reset. Re-join with a new invite. |
| Server unreachable in session-start note | Check `curl <server>/health`; on Railway check deploy logs and `DATABASE_URL`. Work continues normally meanwhile. |
| Stop hook never asks to share | Needs `COMIND_SHARE` unset in that terminal, auto-share on (`comind auto-share`), a linked repo, ≥ 2 newly edited files or a new commit, the 15-min cooldown elapsed, and a reachable server. Tune `min_files_for_share` / `share_cooldown_minutes` in `~/.config/comind/config.json`. |
| Stop hook asks too often | Raise `share_cooldown_minutes`, use `review` mode, or `off` for that repo. |
| `ask_teammate` returns `not_found` but the entry exists | Search is keyword-based: ask with the terms the entry uses (feature names, file names, tags), ask with no topic ("what has alice shared?") for their newest entries, or browse with `comind context list --project <p>`. |
| Server fails: `permission denied to set role "comind_app"` | The DB role the server connects as is not a member of `comind_app`. Run `grant comind_app to <role>;` (the migration grants it to the migrating role). |
| Supabase pooler errors about prepared statements | You're on the transaction pooler (6543): set `DB_STATEMENT_CACHE=false`, or use the session pooler (5432). |
| `cargo test` can't connect to Postgres | Start it: `docker compose up -d` (or `docker-compose up -d`); tests use `postgres://comind:comind@127.0.0.1:54329/comind` unless `DATABASE_URL` is set. |
| macOS asks for Keychain access | Allow `security` access to the `comind` item, or switch to the file store: `COMIND_CREDENTIAL_STORE=file`. |
