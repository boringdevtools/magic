# /kb-ask

Answer questions using the knowledge base, and file good answers back into it.

## Arguments

`$ARGUMENTS` — the question. Add `--save` to file the answer as a wiki page without asking.

## Process

1. Check whether `.kh/search.kb.json` exists.

   **If it exists (fast path):**
   - Tokenize `$ARGUMENTS` into lowercase keywords (split on spaces and punctuation, drop stop words)
   - Look up each keyword in `index` — collect all matching page filenames
   - Rank candidates by number of keyword hits; take the top 5
   - If zero candidates, fall back to reading `.kh/index.kb.md` and selecting pages manually

   **If it does not exist (slow path):**
   - Read `.kh/index.kb.md` and identify relevant pages manually
   - Note: "Run `/kb-index` to build a search index for faster, more accurate answers."

2. Read the candidate wiki pages from `.kh/wiki/`, following `[[links]]` one hop when they look relevant
3. Synthesize a comprehensive answer from their content — as prose, a table, or a list, whichever fits
4. Cite the specific wiki pages used as `[[Page Title]]`

## Filing the answer

An answer that compares, analyses or connects pages is new knowledge; keep it so it compounds.
With `--save` — or when the user agrees after you offer, which you should do for any such answer:

1. Write `.kh/wiki/<kebab-case-question>.md` with frontmatter `type: question`, `tags`,
   `sources` (the cited pages), `created` and `updated`, and sections
   `## Question`, `## Answer`, `## Related Topics` (the cited pages as `[[links]]`)
2. Add a `[[link]]` to the new page from each cited page's Related Topics
3. Add it to `.kh/index.kb.md` under "Questions"
4. Append to `.kh/log.md`: `## [YYYY-MM-DD] query | THE QUESTION` with the page filename
5. Commit changes

## Output

Answer with citations. If the search index was missing or produced zero candidates, say so.
Say whether the answer was filed, and where.
