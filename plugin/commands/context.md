---
description: Review or delete context you have shared
argument-hint: [list | delete <entry-id>]
---
Arguments: $ARGUMENTS

To review, run with the Bash tool and present the entries:

```
"${CLAUDE_PLUGIN_ROOT}/scripts/comind" context list --mine
```

To delete, confirm the entry with the user first (show its title), then run:

```
"${CLAUDE_PLUGIN_ROOT}/scripts/comind" context delete <entry-id>
```
