// @vitest-environment jsdom
import { render } from 'preact';
import { act } from 'preact/test-utils';
import { afterEach, describe, expect, it } from 'vitest';
import { BookmarksWidget } from './BookmarksWidget';
import { ReadItLaterWidget } from './ReadItLaterWidget';
import { SafeLink } from './SafeLink';

const host = document.createElement('div');
document.body.appendChild(host);
afterEach(() => act(() => render(null, host)));

const hrefs = () => [...host.querySelectorAll('a')].map((a) => a.getAttribute('href') ?? '');

describe('outside links in stored files', () => {
  it('shows a read-it-later entry with a javascript: url as text and keeps it listed', async () => {
    const content = JSON.stringify({
      items: [
        {
          id: 'a',
          url: 'javascript:alert(1)',
          name: 'Evil page',
          status: 'new',
          tags: [],
          createdAt: 1,
        },
        {
          id: 'b',
          url: 'https://ok.example/b',
          name: 'Fine page',
          status: 'new',
          tags: [],
          createdAt: 2,
        },
      ],
    });
    await act(() => render(<ReadItLaterWidget content={content} mode="FOCUS" />, host));
    expect(host.textContent).toContain('Evil page');
    expect(hrefs().some((h) => h.toLowerCase().startsWith('javascript'))).toBe(false);
    expect(hrefs()).toContain('https://ok.example/b');
  });

  it('never links a bookmark whose url is not http(s)', async () => {
    const content = JSON.stringify({
      bookmarks: [
        { id: '1', title: 'Evil', url: 'javascript:alert(1)', tags: [] },
        { id: '2', title: 'Fine', url: 'https://ok.example/', tags: [] },
      ],
    });
    await act(() => render(<BookmarksWidget content={content} mode="FOCUS" />, host));
    expect(hrefs().some((h) => h.toLowerCase().startsWith('javascript'))).toBe(false);
    expect(hrefs()).toContain('https://ok.example/');
  });
});

describe('SafeLink', () => {
  it('does not accept a plain string href', () => {
    // @ts-expect-error a plain string is not a SafeUrl
    const bad = <SafeLink href="https://plain.example">x</SafeLink>;
    expect(bad).toBeDefined();
  });
});
