---
description: Show CoMind connection, identity, team and repository status
---
Run with the Bash tool and summarize the result for the user in a few lines:

```
"${CLAUDE_PLUGIN_ROOT}/scripts/comind" status
```

If something is wrong (not connected, server unreachable, token rejected, repository not linked), also run `"${CLAUDE_PLUGIN_ROOT}/scripts/comind" doctor` and suggest the specific fix.
