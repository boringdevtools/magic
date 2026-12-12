# Knowledge Base Schema

## Domain

**Domain**: [Domain name or topic area]

## Wiki Page Format

Each wiki page uses the following structure:

```markdown
---
title: Page Title
type: concept
tags: [tag1, tag2, tag3]
sources: [1714000000000-article.md]
created: YYYY-MM-DD
updated: YYYY-MM-DD
---

## Overview
[Brief summary of the topic]

## Key Concepts
[Main ideas and definitions]

## Details
[In-depth information]

## Related Topics
- [[Link to related page 1]]
- [[Link to related page 2]]
```

## Page Types

- `source`: Summary of one raw source
- `entity`: A person, organisation, product, place or project
- `concept`: An idea, method or term
- `topic`: An overview that ties entities and concepts together
- `question`: A filed answer or analysis

## Index Format

The `.kh/index.kb.md` file lists every page under the section for its type, with a one-line summary:

```markdown
# Knowledge Base Index

## Topics
- [[Page Title 1]] — one-line summary

## Entities
- [[Page Title 2]] — one-line summary
```

## Tags

Standard tags for categorization:

- `concept`: Fundamental ideas
- `definition`: Terminology and definitions
- `procedure`: Step-by-step processes
- `reference`: Reference materials
- `example`: Examples and case studies
- `personal`: Knowledge about the user, e.g. from `/kb-digest`

## Scope

This knowledge base covers:
- [Scope item 1]
- [Scope item 2]
- [Scope item 3]
