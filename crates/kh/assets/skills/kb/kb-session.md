# /kb-session

Summarize this Claude Code session and save it to the knowledge base.

## Arguments

- (no args) — save session summary to KB
- `set-default owner/repo` — set the default KB repo for all projects
- `set owner/repo` — map the current project (basename of $PWD) to a specific KB repo

## Config

Read `~/.claude/kb.json`. Format:

```json
{
  "default": "owner/kb-repo",
  "projects": {
    "my-project": "owner/other-repo"
  }
}
```

Backward-compat: if the file has a top-level `"repo"` field and no `"default"`, treat `"repo"` as `"default"`.

### Resolving the target repo

1. `PROJECT=$(basename "$PWD")`
2. Check `projects[$PROJECT]` — use it if set
3. Fall back to `default`
4. If neither exists, ask once: "What is your default KB repo? (e.g. adam/notes)"
   Then write: `echo '{"default":"OWNER/REPO","projects":{}}' > ~/.claude/kb.json`

### Changing config

**`/kb-session set-default owner/repo`**

```bash
if [ -f ~/.claude/kb.json ]; then
  jq --arg r "OWNER/REPO" '.default = $r' ~/.claude/kb.json > /tmp/kb.json && mv /tmp/kb.json ~/.claude/kb.json
else
  echo '{"default":"OWNER/REPO","projects":{}}' > ~/.claude/kb.json
fi
```

Confirm: "Default KB repo set to OWNER/REPO."

**`/kb-session set owner/repo`**

```bash
PROJECT=$(basename "$PWD")
if [ -f ~/.claude/kb.json ]; then
  jq --arg p "$PROJECT" --arg r "OWNER/REPO" '.projects[$p] = $r' ~/.claude/kb.json > /tmp/kb.json && mv /tmp/kb.json ~/.claude/kb.json
else
  jq -n --arg p "$PROJECT" --arg r "OWNER/REPO" '{"default":"","projects":{($p):$r}}' > ~/.claude/kb.json
fi
```

Confirm: "Project \"$PROJECT\" mapped to OWNER/REPO."

## Write the summary

(When saving a session — no args)

Summarize this session concisely (under 300 words):
- What project/repo was worked on
- What was built or changed — name specific files, functions, decisions
- Problems encountered and how they were resolved
- Anything worth remembering for future sessions

## Save to KB

Resolve the target repo (see above), then write via `gh` CLI:

~~~bash
REPO=<resolved-repo>
TIMESTAMP=$(date +%s)
DATE=$(date +%Y-%m-%d)
PROJECT=$(basename "$PWD")
SLUG="$PROJECT-session"
CONTENT=$(printf -- '---
title: "Session: %s – %s"
url: '"''"'
date: %s
processed: false
tags: [session]
---

%s' "$PROJECT" "ONE_LINE_SUMMARY" "$DATE" "FULL_SUMMARY" | base64 -w 0)
gh api "repos/$REPO/contents/.kh/raw/$TIMESTAMP-$SLUG.md"   --method PUT   --field message="note: add session summary for $PROJECT"   --field "content=$CONTENT"
~~~

Confirm with the path that was written.
