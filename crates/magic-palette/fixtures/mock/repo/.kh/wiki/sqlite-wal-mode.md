---
title: "SQLite WAL mode"
type: tool
tags: [db, sqlite]
---

# SQLite WAL mode

Write-ahead logging lets readers and one writer work at the same time.

```sql
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
```

Checkpoints move the log back into the main file. Used by [[Local-first software]] designs.
