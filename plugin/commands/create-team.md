---
description: Create a CoMind team on your server and get an invite link
argument-hint: <server-url> <team name> <your name> [project-slug]
---
Create a CoMind team for the user.

Arguments: $ARGUMENTS

You need: the CoMind server URL (https://…), a team name, the user's display name, and optionally a first project slug (lowercase, dashes, e.g. `acme-api`; suggest one based on this repository's name). Ask for anything missing. If the server requires a team-creation token, ask the user to provide it and pass `--creation-token`.

Run with the Bash tool:

```
"${CLAUDE_PLUGIN_ROOT}/scripts/comind" create-team --server <url> --team "<team name>" --name "<display name>" --project <slug>
```

Show the user the invite link from the output and explain that teammates run `/comind:join <invite-link> <their name>` in Claude Code. Mention that `comind project link <team>/<project> --shared` writes a `.comind.json` they can commit so every teammate's agent resolves the same project.
