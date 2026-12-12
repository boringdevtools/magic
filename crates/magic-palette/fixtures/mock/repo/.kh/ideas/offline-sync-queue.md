---
title: Offline write queue for the palette
status: exploring
product: palette
tags: [sync, reliability]
links:
  - https://docs.github.com/en/rest/repos/contents
created: 2026-11-02T10:00+01:00
updated: 2026-12-08T17:20+01:00
---

# Offline write queue for the palette

Queue palette writes while offline and replay them against the repo when the network is back.

## Log

- 2026-12-08 17:20 · claude · Compared an append-only journal with a per-file patch queue.
- 2026-11-20 09:45 · human · Hit a lost capture on the train.
- 2026-11-02 10:00 · human · Created.

## Challenges

- [x] Does the contents API reject stale shas reliably?
- [ ] How to show queued writes in the UI?
- [ ] What happens on conflicts after a long offline period?

## Braindump

Journal file under the state dir, one JSON line per write.
Replay on the next successful request; stop at the first conflict.
