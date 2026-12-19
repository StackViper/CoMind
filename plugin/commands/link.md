---
description: Link this repository to a CoMind project
argument-hint: <project or team/project> [--shared]
---
Link the current repository to a CoMind project so context is shared and retrieved for it.

Arguments: $ARGUMENTS

If no project was given, first run `"${CLAUDE_PLUGIN_ROOT}/scripts/comind" project list` and ask the user which project to use. Then run:

```
"${CLAUDE_PLUGIN_ROOT}/scripts/comind" link <project>
```

Add `--shared` only if the user wants a committed `.comind.json` at the repository root (recommended for teams: every teammate's agent then resolves the same project automatically). Report the result.
