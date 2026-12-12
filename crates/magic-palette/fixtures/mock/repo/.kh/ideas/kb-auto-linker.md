---
title: Auto-link wiki pages
status: exploring
product: kaihuman
tags: [wiki, ai]
created: 2026-10-28T19:20+01:00
updated: 2026-12-02T08:40+01:00
---

# Auto-link wiki pages

After a raw note is processed, propose [[wikilinks]] to existing pages.

## Log

- 2026-12-02 08:40 · claude · Tried title and alias matching; titles alone give too many false positives.
- 2026-10-28 19:20 · human · Created.

## Challenges

- [ ] Avoid linking inside code blocks
- [ ] Show a diff before applying

## Braindump

Backlinks already exist, so one more pass over the page list is cheap.
