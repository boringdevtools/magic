# Knowledge Base

This repo is a personal knowledge base. Claude maintains the wiki; the user curates sources and
asks questions.

## Structure

```
.kh/
  raw/          # Sources: pinned articles, clippings, notes, digests (frontmatter: processed: false → true)
  raw/processed # Sources already ingested
  journal/      # Human-readable monthly log — one YYYY-MM.md, each source verbatim
  assets/       # Images downloaded with sources, linked as /.kh/assets/...
  wiki/         # Compiled knowledge pages with backlinks
  schema.md     # Domain definition and page format rules
  index.kb.md   # Master index of all wiki pages
  log.md        # Append-only history of every operation
.claude/commands/
  kb-ingest.md  # /kb-ingest — compile raw sources into wiki pages + journal
  kb-index.md   # /kb-index  — build search index from wiki pages
  kb-lint.md    # /kb-lint   — audit, repair and suggest what to research next
  kb-ask.md     # /kb-ask    — answer questions from wiki, filing good answers back
  kb-digest.md  # /kb-digest — summarise tracked personal data into a raw source
  kb-agent-capture.md  # /kb-agent-capture — capture via the native app's automation server
.agents/skills/kh-ideas/  # Ideas skill for every agent (a copy lives in .claude/skills/)
```

## Workflow

1. Sources land in `.kh/raw/` with `processed: false` — from the browser extension, the console's
   "Add note", `/kb-session`, or `/kb-digest`
2. Run `/kb-ingest` to compile them into `.kh/wiki/` pages, append each verbatim to the monthly
   journal `.kh/journal/YYYY-MM.md`, and move them to `.kh/raw/processed/`
3. Run `/kb-index` to rebuild `.kh/search.kb.json` from all wiki pages
4. Run `/kb-ask <question>` to query the knowledge base; file useful answers with `--save`
5. Run `/kb-lint` periodically to fix contradictions, stale claims, orphans and gaps
6. Run `/kb-digest` weekly so the wiki keeps up with the user's own data

## Page types

Every wiki page has a `type` in its frontmatter:

| Type | Holds |
|---|---|
| `source` | Summary of one raw source |
| `entity` | A person, organisation, product, place or project |
| `concept` | An idea, method or term |
| `topic` | An overview that ties entities and concepts together |
| `question` | A filed answer or analysis from `/kb-ask` |

Frontmatter: `title`, `type`, `tags`, `sources` (raw filenames or page titles), `created`, `updated`.
Filenames are the title in kebab-case, e.g. `.kh/wiki/spaced-repetition.md`.

## Log

`.kh/log.md` is append-only. Every operation adds one heading, followed by details:

```
## [YYYY-MM-DD] <op> | <title>
```

`<op>` is one of `ingest`, `query`, `lint`, `index`, `digest`.

## Ideas

Product and feature ideas live in `.kh/ideas/<slug>.md`, one file per idea, with a `status`
(`seed`, `exploring`, `committed`, `shipped`, `parked`, `dropped`) in the frontmatter and
the sections `## Log` (newest first, never edited), `## Challenges` (checked off, never removed)
and `## Braindump` (only grows). Follow the `kh-ideas` skill (`.agents/skills/kh-ideas/SKILL.md`)
before you create or change an idea; it says what goes where and how little to write.

Ideas are notes that every kaihuman app reads from the default branch, so an idea change on
another branch stays invisible until it is merged. Before you commit a change that touches only
`.kh/ideas/`, ask the user once per session: "May I commit idea changes directly to <default
branch>?" If they agree, commit those changes on top of the latest default branch and push there,
with no extra branch or pull request. If they decline, or the push is refused, keep the change on
your branch and say in one line that it needs a merge. Never put other files in such a commit.

## Business

If `.kh/business/` exists, it holds clients, time, payments and invoice drafts as plain files. Follow
the `kh-business` skill (`.agents/skills/kh-business/SKILL.md`) before you touch them: agents write
drafts only, and never change issued files under `offers/` or `invoices/`.

## Guidelines

- Always read `.kh/schema.md` before creating or editing wiki pages
- Wiki pages use `[[wikilink]]` syntax for cross-references
- Keep raw files intact after processing — only the frontmatter changes
- The index in `.kh/index.kb.md` is the canonical entry point for navigation
