---
name: kh-ideas
description: Create and update product or feature ideas in .kh/ideas/<slug>.md (kaihuman). Use before you create or change an idea file, or when the user says "idea", "log this idea" or "add a challenge".
---

# kh-ideas

One file per idea: `.kh/ideas/<slug>.md`. The slug is 2-40 lowercase letters, digits and `-`.
Prefer the `kh` CLI (`kh idea ...`); edit the file by hand only when `kh` is not available, and
then follow the same rules.

## File shape

```markdown
---
title: "Offline sync"
status: seed
product: kaihuman
tags: [sync]
created: 2026-10-13T09:12+02:00
updated: 2026-10-13T09:12+02:00
---

# Offline sync

One or two sentences: what it is and why. Rewritten when the idea changes.

## Log

- 2026-10-13 09:12 · claude · Created.

## Challenges

- [ ] An open question or risk
- [x] A resolved one

## Braindump

Raw thoughts, only ever appended.
```

`status` is one of `seed`, `exploring`, `committed`, `shipped`, `parked`, `dropped`.

## Rules, one per part

- Summary (under the title): the only part you rewrite. Keep it short.
- `## Log`: newest first, never edited or removed. One line per entry: `- YYYY-MM-DD HH:MM · <author> · <text>`.
  The author is `human` or your short lowercase name (`claude`, `gemini`).
- `## Challenges`: add `- [ ] ...`; check off with `- [x]`; never remove.
- `## Braindump`: only grows. Headings inside it are written as `###` so they never end the section.
- Every change touches `updated`. A status change also adds a log entry (`Status a → b. reason`).

## Commands

```bash
kh idea list [--status S] [--product P] [--all]   # open ideas by recent activity
kh idea find <words...>                           # resolve "the palette idea" to a slug
kh idea show <slug>
kh idea new "Title" [--id slug] [--product P] [--tag T] [--by claude]
kh idea log <slug> "what happened" --by claude
kh idea challenge <slug> "open question"
kh idea dump <slug> "raw text"
kh idea summary <slug> "new summary"
kh idea status <slug> exploring --reason "why" --by claude
kh idea import < handoff.txt                      # fenced kh-idea blocks from a chat app
```

Find the idea first (`kh idea find`), then change it. Write as little as is useful: a log line
is one sentence, a challenge is one question.
