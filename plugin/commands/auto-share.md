---
description: Turn automatic context sharing on, off, or to review mode
argument-hint: on | off | review [--repo]
---
Arguments: $ARGUMENTS

- `on`: after meaningful work the agent shares a summary automatically.
- `review` (the default): the agent drafts the summary and asks the user before sharing.
- `off`: nothing is shared automatically (manual `/comind:share` still works).
- `--repo`: apply only to this repository (writes `autoShare` to `.comind.json`).

With no arguments, show the current mode. Run with the Bash tool:

```
"${CLAUDE_PLUGIN_ROOT}/scripts/comind" auto-share <mode> [--repo]
```

Report the new setting. Prompt hints (keywords only) can be toggled separately with `"${CLAUDE_PLUGIN_ROOT}/scripts/comind" hints on|off`.
