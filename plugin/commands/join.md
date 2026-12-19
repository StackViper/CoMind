---
description: Join a CoMind team with an invite link
argument-hint: <invite-link> <your name>
---
Join the user's CoMind team.

Arguments: $ARGUMENTS

The first argument is the invite link (or code); the rest is the user's display name. If either is missing, ask the user for it before running anything.

Run this with the Bash tool, quoting the name:

```
"${CLAUDE_PLUGIN_ROOT}/scripts/comind" join <invite-link> --name "<display name>"
```

Report the team, the projects the user can access, and whether this repository was linked to a project. If it was not linked, suggest `/comind:link <project>`. Team context tools work immediately; the session-start summary appears from the next session.
