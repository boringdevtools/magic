# search: ask the web, keep the answer (plan)

Chosen by the owner on 2026-12-29: command, private repository, window and palette entry in one go.

## Goal

One question, several engines at the same time, a short answer whose claims can be checked, found again in a second, a few
KB per search.

## Decisions

- D1 Engines: Claude's web search, Exa and Firecrawl; free ones (GitHub, Stack Exchange, Hacker News, arXiv) when the
  question is for them; Tavily as a spare. Brave's terms forbid to store results, Google's forbid to mix or analyse them
  (checked 2026-12-29), so Google is only a browser tab (`g`).
- D2 Merge by rank (reciprocal rank fusion, k = 60): engines do not share a scale, and pages that several find are better.
- D3 One Claude writes the answer. It reads page texts as files, so nothing is lost on the way. Several agents only on
  demand, through Claude Code's own `/deep-research` (`d`).
- D4 Each source holds a sentence of its page. The program compares it, not a model (`magic search check`, exit 4).
- D5 One Markdown file per search in a private repository of its own. Results and page texts stay in the cache for 30 days.
  Measured: 1,000 searches = 3.6 MB of files and 3.4 MB of git.
- D6 No index and no database: all files are read for `list`; 1,000 of them take well under 0.1 s.
- D7 Web pages are material, never instructions: Claude may edit one file, and run only `more` and `check` for this search.
- D8 Asked again = the old answer, `--again` searches anew.
- D9 The main view is a web page from a server on this computer (asked for by the owner on 2026-12-29); Claude Code stays a
  terminal beside it. Keys as in the terminal view, which stays for SSH and computers without a browser. Text of web
  pages never becomes HTML in it, and its policy forbids scripts and pictures from elsewhere.

## Later

- Add the page that is open in Chrome with a key.
- A mark on answers that are old for their subject.
