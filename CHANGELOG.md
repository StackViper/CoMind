# Changelog

All notable changes to CoMind are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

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
- Asking "what has Shivam shared?" without a topic returns that teammate's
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
