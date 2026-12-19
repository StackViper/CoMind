---
description: Create an invite link for your CoMind team
argument-hint: [project-slug ...]
---
Create a CoMind invite (team owners and admins only).

Arguments: $ARGUMENTS — optional project slugs the invitee should get access to. If none are given and this repository is linked, include its project.

Run with the Bash tool:

```
"${CLAUDE_PLUGIN_ROOT}/scripts/comind" invite --project <slug> [--project <slug> ...]
```

Show the invite link, its expiry and number of uses, and the exact command teammates run: `/comind:join <invite-link> <their name>`.
