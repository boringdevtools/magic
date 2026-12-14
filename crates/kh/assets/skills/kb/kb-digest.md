# /kb-digest

Turn the personal data tracked in this repo into a raw source, so the knowledge base learns about
the user and not only about the articles they read.

## Arguments

- (no args) — from the day after the last `digest` entry in `.kh/log.md` until today; the last 7 days
  if there is none
- `YYYY-MM-DD..YYYY-MM-DD` — an explicit period
- `YYYY-Www` — an ISO week, e.g. `2026-W38`

## Sources

Look in the app folder `.kh/` (or `.lifeos/` in older repos) and read what changed in the period.
`git log --since=START --until=END -p -- PATH` shows the lines added in the period for files
whose rows carry no date.

| File | What to take |
|---|---|
| `*.actionlog.md` | What was done, grouped by `#tag`, with counts |
| `dump.md`, `quicknotes/` | Ideas and notes worth keeping |
| `*.todos.md` | Tasks completed (`- [x]`) and tasks added |
| `*.habit.csv` | Completion rate and streak per habit |
| `*.data-collection.csv` | Measurements, with min / max / average and the trend |
| `*.consumption.csv` | Totals per category |
| `*.events.csv` | Events that happened or were planned |
| `*.readitlater.json`, `*.bookmarks.json` | New items, as leads for future sources |
| `*.travel.json` | Trips taken or planned, with dates, destinations and total cost |
| `*.vacation.json` | Vacation research: candidate destinations with status, rating, price and links |

Skip the knowledge base itself: `.kh/raw/`, `.kh/wiki/`, `.kh/assets/`, `log.md`,
`index.kb.md`, `search.kb.json`, `schema.md`. Never modify the files you read.
Leave out anything that looks like a secret (passwords, tokens, account numbers).

## Write the digest

Write `.kh/raw/END-digest-LABEL.md`, where LABEL is the ISO week or `START_END`:

```markdown
---
title: "Personal digest: START – END"
url: ''
date: END
period: START..END
processed: false
tags: [digest, personal]
---

## Highlights
## Activities
## Habits
## Measurements
## Consumption
## Events
## Tasks
## Notes and ideas
## Leads
```

Keep the numbers exact and say which file each section comes from. Drop empty sections.

## Finish

1. Append to `.kh/log.md`: `## [YYYY-MM-DD] digest | START..END`
2. Commit changes
3. Suggest running `/kb-ingest` so the digest updates the wiki pages about the user
   (goals, health, habits, projects)
