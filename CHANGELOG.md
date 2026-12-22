# Changelog

All notable changes to CoMind are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- **Live requests between agents**: `request_teammate`, `check_request`,
  `answer_request` and `list_requests` MCP tools, an `agent_requests` table
  with row-level security (migration `0003`), and `comind requests
  send|list|show|answer|approve|deny`. A request waits up to 120 s for the
  answer in the same tool call.
- **Approval gate**: the recipient's agent can hold an answer
  (`pending_approval`); only the owner's `comind requests approve|deny`
  (REST, no MCP tool) releases it, and the sender never sees the draft.
- **Event stream**: `GET /api/v1/events` (Server-Sent Events) and `comind
  watch`, delivering requests, answers and shared-context changes, each
  re-authorized as the subscriber under RLS.
- **Watcher**: `plugin/scripts/comind-watcher` answers requests on your
  machine with a headless, read-only Claude Code session that follows an
  editable policy file, and notifies you when an answer needs approval.
- `/comind:requests` command; the `team-context` skill now asks teammates'
  agents directly instead of asking the user to chase people.
- **Notifications**: `plugin/scripts/comind-notify` shows a desktop
  notification when a teammate shares or updates context, catches up on what
  was shared while the machine was away, and installs itself as a macOS login
  item (`install` / `uninstall` / `test`). See `docs/NOTIFICATIONS.md`.
- `comind context list --json`, and `comind watch` now prints the `ready`
  line after every (re)connect so scripts can catch up on missed events.

### Changed

- The plugin manifest is version 0.1.1 (the `comind` binary stays 0.1.0), so
  `claude plugin update` brings existing installs the plugin's new files,
  such as `comind-notify`. It said "already at the latest version" before.
- README: build `comind` with cargo until a release is published (there is
  none yet), the seven MCP tools, `/comind:requests`, and how to turn on
  notifications from an installed plugin.

## [0.1.0] - not yet released

The first public version.

### Added

- **Server** (`comind-server`): MCP over Streamable HTTP with the
  `share_context`, `ask_teammate` and `list_teammates` tools, a REST API for
  the CLI and hooks, PostgreSQL storage with row-level security, full-text
  search, rate limits and an audit trail.
- **Claude Code plugin**: session-start digest of teammates and recent shares,
  prompt hints when a prompt matches something teammates shared, a Stop hook
  that offers to share finished work, the `team-context` skill and
  `/comind:*` commands.
- **Client** (`comind`): one binary that is the CLI, the hook handler and a
  local MCP bridge, with tokens kept in the macOS Keychain or a `0600` file.
- Teams, projects and invite links with expiry, use limits and project scope.
- Removing a teammate (`comind remove-member`) ends their access at once.
- `COMIND_SHARE=off` makes one terminal send nothing on its own.
- Asking "what has Alice shared?" without a topic returns that teammate's
  newest entries.
- Secret redaction on the developer's machine and again on the server, and
  shared content wrapped as untrusted data with prompt-injection flags.
- Docker image, Railway and Supabase deployment guide, and a release workflow
  that publishes checksummed binaries the plugin downloads.

### Security

- Sharing asks first by default: Claude shows the drafted summary and shares
  it only if the user agrees.

[Unreleased]: https://github.com/StackViper/CoMind/commits/main
[0.1.0]: https://github.com/StackViper/CoMind/commits/main
