# /kb-lint

Audit and repair the knowledge base, then suggest where it should grow.

## Audits

Check for:
- **Contradictions**: Conflicting information in wiki pages about the same topic, including
  unresolved `> [!warning] Contradiction` callouts
- **Stale claims**: Claims superseded by a newer source — compare each page's `sources` and
  `updated` date with later sources on the same subject
- **Orphans**: Wiki pages not referenced in index.kb.md or without any inbound `[[link]]`
- **Dead links**: Wiki pages linking to non-existent pages
- **Missing links**: Related pages that should be linked but aren't
- **Missing pages**: Entities or concepts mentioned on two or more pages that have no page of their own
- **Frontmatter**: Pages without a valid `type` (source, entity, concept, topic, question),
  `sources`, `created` or `updated`
- **Index drift**: Index structure not matching actual wiki organization
- **Data gaps**: Topics with a single source, or questions the wiki cannot answer yet

## Repairs

Fix automatically where possible:
- Add missing backlinks between related pages
- Remove dead links from pages
- Update index.kb.md to include orphaned pages
- Add missing cross-references
- Create stub pages for missing entities and concepts, citing the pages that mention them
- Rewrite stale claims when a newer source clearly supersedes them, keeping the old claim with its
  date and source

Leave genuine contradictions for the user; list them instead of picking a side.

## Suggestions

Finish with:
- 3–5 questions worth investigating next, based on the gaps found
- Kinds of sources that would fill them (articles, papers, data to start tracking)

## Output

Append to `.kh/log.md` under `## [YYYY-MM-DD] lint | N issues, M repairs`:
- Issues found
- Repairs made
- Recommendations for manual review
- Suggested questions and sources
