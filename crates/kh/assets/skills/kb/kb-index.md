# /kb-index

Build or rebuild the search index for the knowledge base.

## Process

1. List all wiki pages in `.kh/wiki/`
2. For each page:
   - Read title, type and tags from frontmatter
   - Extract 10–20 key terms and noun phrases from the content (concepts, names, technologies, topics)
   - All index terms must be lowercase
3. Build the output structure (see format below)
4. Write to `.kh/search.kb.json`
5. Append to `.kh/log.md`: `## [YYYY-MM-DD] index | N pages, M terms`

## Output format

```json
{
  "version": "1",
  "built": "YYYY-MM-DD",
  "pages": {
    "react-hooks.md": {
      "title": "React Hooks",
      "type": "concept",
      "tags": ["react", "hooks", "frontend"],
      "keywords": ["usestate", "useeffect", "custom hook", "rules of hooks"]
    }
  },
  "index": {
    "react": ["react-hooks.md", "react-context.md"],
    "hooks": ["react-hooks.md"],
    "usestate": ["react-hooks.md"]
  }
}
```

`pages` is a flat map of wiki filename → metadata + extracted keywords.
`index` is an inverted map of term → list of filenames that contain it.
Include title words, tags, and extracted concepts in the index — not stop words.

## Notes

- A full rebuild is safe to run at any time; it overwrites the previous index
- Run after every `/kb-ingest` to keep the index current
- For large wikis (100+ pages), process in batches of 20 and merge results before writing
