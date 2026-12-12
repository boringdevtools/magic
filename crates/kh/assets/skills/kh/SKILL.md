---
name: kh
description: Read and write a kaihuman repository (notes, todos, ideas, knowledge base, wiki, prompts, commands, action log, braindumps, business files) with the `kh` CLI. Use when the user asks you to add, find or change anything in their kaihuman repo.
---

# kh

`kh <noun> <verb>` works on a kaihuman repository: the GitHub repo of `kh repo use`, `--repo
owner/name`, or a local clone (`--dir <path>`, or the current folder when it has `.kh/`).
`kh status` says which one. `kh help --agent` lists every command, one per line.

## Output

- Not a terminal (or `--json`): one JSON object per line. Lists print one object per item with
  `kind`, `path` and `id`. Writes print `{"ok":true,"action":"idea.log","path":...,"id":...,"commit":...}`.
- Errors go to stderr as `{"error":{"code":...,"message":...}}`.
- Exit codes: 0 ok, 1 error, 2 usage, 3 auth, 4 conflict, 5 not found, 6 invalid.
- `--dry-run` prints the changes and writes nothing. A destructive command needs `--yes`.
- `--message "..."` replaces the commit message. Text arguments can come from stdin.

## Knowledge base and wiki

```bash
kh kb setup --check          # exit 6 when skills, scaffold or CLAUDE.md section are missing
kh kb setup                  # one commit: .kh/ scaffold, /kb-* commands, kh-ideas skill
kh kb add "text" --title T --tag t    # raw note .kh/raw/<ms>-<slug>.md (stdin without text)
kh kb list raw|wiki|processed|journal
kh kb cat <name>
kh kb find <words...>        # .kh/search.kb.json, else a scan of the wiki
kh wiki list [--tag T] [--type concept]
kh wiki show|links|backlinks <page>   # page = title, filename or path
kh wiki resolve <target> [--from path]
```

## Ideas (`.kh/ideas/<slug>.md`, follow the `kh-ideas` skill)

```bash
kh idea list [--status S] [--product P] [--all] [--sort activity|created|title]
kh idea find <words...>
kh idea show <slug>
kh idea new "Title" [--id slug] [--product P] [--tag T] [--by claude]
kh idea log|challenge|dump|summary <slug> "text"
kh idea status <slug> exploring --reason "why"
kh idea import < handoff.txt          # fenced ```kh-idea blocks from a chat app
```

## Braindumps, prompts, commands, log

```bash
kh dump list | show <id> | new "text" | rm <id> | promote <id>   # promote = new idea
kh prompt list|show|add|rm            # *.prompts.md
kh command list|show|add|rm           # *.commands.md
kh command fill <title> key=value    # prints the command; it never runs it
kh log list [--file F] [--tag T] [--since YYYY-MM-DD] [--scope business|personal]
kh log add "text" [--tag T] [--file F] [--client slug]
```

Never edit `.kh/` files by hand when a `kh` command does the job: the commands keep the file
formats and write one commit per action.
