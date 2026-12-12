# /kb-ingest

Ingest raw sources into the knowledge base wiki.

## Arguments

- (no args) — interactive: go through `.kh/raw/` one source at a time and discuss each with the user before writing
- `FILENAME` — ingest only `.kh/raw/FILENAME`, interactively
- `--batch` — ingest every source without stopping to discuss (for unattended runs)

## Process

1. Read `.kh/schema.md` and the conventions in `CLAUDE.md` (page types, frontmatter, log format)
2. Read `.kh/index.kb.md` to learn which pages already exist
3. List `.kh/raw/` — process only direct children (files), not `.kh/raw/processed/`
4. For each source, oldest first:
   1. Read it fully, including any images it links under `/.kh/assets/`
   2. Read the existing wiki pages it touches (use the index and `.kh/search.kb.json` if present)
   3. **Discuss (skip with `--batch`)**: tell the user
      - 3–7 key takeaways
      - the pages you plan to create or update, with one line each on what changes
      - any claim that contradicts an existing page, naming both sources
      Then ask what to emphasise, correct or skip, and wait for the answer before writing.
   4. Write a `type: source` page summarising the source, with `sources: [FILENAME]`
   5. Create or update the `entity`, `concept` and `topic` pages it informs — a single source
      often touches 10–15 pages. Add the source to each page's `sources` list and bump `updated`
   6. Where the source contradicts a page, keep both claims and mark them:
      `> [!warning] Contradiction — [[Source A]] says X, [[Source B]] says Y`
   7. Add `[[wikilinks]]` both ways between related pages
   8. Add new pages to `.kh/index.kb.md` under the section for their type
   9. Append to `.kh/log.md`: `## [YYYY-MM-DD] ingest | SOURCE TITLE`, followed by a bullet list of
      the pages created and updated
   10. Update the source's frontmatter to `processed: true` and move it to `.kh/raw/processed/`
   11. Append the source to the monthly journal `.kh/journal/YYYY-MM.md` (month from its `date`,
       fallback today). If the file is new, start it with a single `# YYYY-MM` heading. Append, in
       chronological order, a `## [YYYY-MM-DD HH:MM] <source title>` section with the source body
       verbatim. The journal is the human-readable log of what came in; the wiki is the synthesis.
5. Commit changes with a meaningful message

## Moving a processed file

For each `.kh/raw/FILENAME.md`, after updating its frontmatter:

~~~bash
REPO=owner/repo   # the repo being operated on
SHA=$(gh api repos/$REPO/contents/.kh/raw/FILENAME.md --jq '.sha')
CONTENT=$(printf '%s' "UPDATED_CONTENT_WITH_PROCESSED_TRUE" | base64 -w 0)
gh api repos/$REPO/contents/.kh/raw/processed/FILENAME.md   --method PUT   --field message="chore: ingest FILENAME"   --field "content=$CONTENT"
gh api repos/$REPO/contents/.kh/raw/FILENAME.md   --method DELETE   --field message="chore: move FILENAME to processed"   --field sha=$SHA
~~~

## Input

Files in `.kh/raw/` (direct children only — skip the `processed/` subdirectory).
Apart from the `processed` flag, never change a source's content: it is the ground truth the
wiki is checked against.

## Output

- A `source` page per ingested file, plus updated entity, concept and topic pages in `.kh/wiki/`
- Updated `.kh/index.kb.md` with new entries
- One `ingest` entry per source in `.kh/log.md`
- Each source appended verbatim to the monthly journal `.kh/journal/YYYY-MM.md`
- Ingested files moved to `.kh/raw/processed/` with `processed: true` in frontmatter

## After ingestion

Run `/kb-index` to rebuild `.kh/search.kb.json` with the new wiki pages.
