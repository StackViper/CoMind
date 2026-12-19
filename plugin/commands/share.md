---
description: Share a summary of your recent work with your team's agents
argument-hint: [what to emphasize]
---
Publish a CoMind context entry about the work done in this session.

Focus (optional): $ARGUMENTS

Review what changed (the conversation and `git diff`/`git log` for this session) and call the comind `share_context` tool once with:
- a specific `title` and a concise `summary` of what changed and why;
- the right `category` (feature, architecture, decision, bugfix, api, refactor, finding, status, other);
- `details`: decisions with rationale, API changes, limitations, pending work, bugs fixed, findings — whichever apply;
- relevant `files` and `tags`.

Never include secrets, tokens, passwords, connection strings, environment variable values or raw conversation. Afterwards tell the user what was shared (title, URI, status) and whether anything was redacted.
