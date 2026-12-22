# Notifications when a teammate shares

Shared context reaches teammates the next time their Claude Code session
starts or a prompt touches it. `comind-notify` also tells the person: a
desktop notification appears as soon as a teammate shares or updates an entry
in a project you are in.

```
alice's session                    server                        bob's Mac
  share_context ─────────────────▶ context_entries (RLS) ──SSE──▶ comind watch
                                                                    └▶ comind-notify
                                                                         "CoMind: @alice shared"
                                                                         acme/api
                                                                         Retry the upload queue
```

Nothing changes on the server: `comind-notify` follows the same event stream
as the [watcher](LIVE_REQUESTS.md), on your machine.

## Turn it on

```bash
# macOS: runs now and at every login (a launchd agent)
~/.claude/plugins/marketplaces/comind/plugin/scripts/comind-notify install
# or, in a checkout
plugin/scripts/comind-notify install

~/.config/comind/bin/comind-notify test        # one test notification
~/.config/comind/bin/comind-notify uninstall   # stop it and remove the login item
```

The first path is the plugin marketplace's copy of this repository; if the
script is not there, run `claude plugin marketplace update comind`.

`install` copies the script to `~/.config/comind/bin/comind-notify`, so a
plugin update that moves the plugin folder does not break it. Run `install`
again after a plugin update to get the newer script.

If no notification appears, allow notifications for **Script Editor** in
System Settings > Notifications: macOS shows script notifications under that
app.

Elsewhere, run `comind-notify` in the foreground or from your desktop
session's autostart (for example a systemd user service); it uses
`notify-send` when `osascript` is missing.

## What you are told

| Event | Notification |
|---|---|
| A teammate shares an entry | `CoMind: @alice shared`, the project, the title |
| A teammate updates an entry | `CoMind: @alice updated`, the project, the title |
| More than 3 new entries while you were away | One summary: `CoMind: 5 new from teammates` |
| An entry flagged for instruction-like text | The title starts with `[flagged: check before using]` |
| You share something | Nothing |

Each version of an entry notifies once (`~/.config/comind/notify-seen`). On the
very first run, entries that already exist are marked as seen without a
notification.

## Away, asleep, offline

Live events are not stored, so `comind-notify` catches up instead: every time
`comind watch` (re)connects (start, wake from sleep, a network change, the
server's 30-minute stream refresh) it reads `comind context list --json` and
shows what it has not shown yet. The event stream also reports `lagged` when
the server dropped events for a slow subscriber; that triggers the same
catch-up.

Catch-up needs a `comind` with `context list --json` and the `ready` line in
`comind watch`. With an older `comind`, live notifications still work and the
script says on start that catch-up is off.

## Settings

| Variable | Default | |
|---|---|---|
| `COMIND_NOTIFY_PROJECT` | every project you are in | Only this project (`team/slug`) |
| `COMIND_NOTIFY_LOG` | `~/.config/comind/logs/notify.log` | Every notification, catch-up and stream message |
| `COMIND_BIN` | `comind` on PATH, then `~/.cargo/bin/comind` | Which `comind` to run |

`install` records these, plus `COMIND_HOME`, `COMIND_CREDENTIAL_STORE` and
`COMIND_ALLOW_INSECURE`, in the launchd agent. It never records
`COMIND_TOKEN`.

## Security

- **What it can see:** exactly what `comind watch` and `comind context list`
  return for your token: entries in your projects, re-checked under row-level
  security for every event.
- **Teammates' text is data:** titles and names are passed to `osascript` as
  arguments, never spliced into the AppleScript source, with control
  characters removed and titles cut at 180 characters. The script never runs
  anything an entry says.
- **Local state:** `notify-seen` holds entry ids and versions only.

## Limits

- A machine is only notified while it is on and the script runs; the catch-up
  covers the newest 50 entries.
- Notifications cannot be clicked through to an entry; open it with
  `comind context list` or ask Claude.
