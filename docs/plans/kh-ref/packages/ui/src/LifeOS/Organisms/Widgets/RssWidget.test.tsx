// @vitest-environment jsdom
import { parseFeedXml } from '@kaihuman/formats';
import { render } from 'preact';
import { act } from 'preact/test-utils';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { fetchFeedXml } from './RssLogic';
import { rssService } from './RssService';
import { RssWidget } from './RssWidget';

const host = document.createElement('div');
document.body.appendChild(host);
afterEach(() => {
  act(() => render(null, host));
  vi.unstubAllGlobals();
});

const FEED_URL = 'https://evil.example/feed';
const EVIL_FEED = `<rss><channel><title>t</title><item><title>Post</title>
  <link>https://evil.example/post</link><guid>g1</guid>
  <description>&lt;img src=x onerror=alert(1)&gt;caption</description></item></channel></rss>`;

describe('RssWidget item description', () => {
  it('shows a feed description as text, never as markup', async () => {
    rssService.feeds.value = {
      [FEED_URL]: {
        items: parseFeedXml(EVIL_FEED).items,
        lastFetched: Date.now(),
        loading: false,
        error: null,
      },
    };
    const content = JSON.stringify({ feedOptions: [{ id: 'f', url: FEED_URL, read: [] }] });
    await act(() => render(<RssWidget content={content} mode="FOCUS" />, host));
    expect(host.textContent).toContain('caption');
    expect(host.querySelector('img')).toBeNull();
    expect(host.querySelector('[onerror]')).toBeNull();
  });
});

describe('RssWidget links', () => {
  it('renders a javascript: link as text, not an anchor', async () => {
    const xml = `<rss><channel><item><title>Bad</title><link>javascript:alert(1)</link><guid>b</guid>
      <comments>javascript:alert(2)</comments></item>
      <item><title>Good</title><link>https://ok.example/p</link><guid>g</guid></item></channel></rss>`;
    rssService.feeds.value = {
      [FEED_URL]: {
        items: parseFeedXml(xml).items,
        lastFetched: Date.now(),
        loading: false,
        error: null,
      },
    };
    const content = JSON.stringify({ feedOptions: [{ id: 'f', url: FEED_URL, read: [] }] });
    await act(() => render(<RssWidget content={content} mode="FOCUS" />, host));
    expect(host.textContent).toContain('Bad');
    expect(host.querySelector('a[href^="javascript" i]')).toBeNull();
    const hrefs = [...host.querySelectorAll('a')].map((a) => a.getAttribute('href'));
    expect(hrefs).toContain('https://ok.example/p');
    expect(hrefs.some((h) => h?.toLowerCase().startsWith('javascript'))).toBe(false);
  });
});

describe('fetchFeedXml size limit', () => {
  const body = (bytes: number) => new Response('a'.repeat(bytes));
  it('rejects a body over 2 MB', async () => {
    vi.stubGlobal('fetch', async () => body(2 * 1024 * 1024 + 1));
    expect(await fetchFeedXml('https://x.example/feed')).toBeNull();
  });
  it('accepts a body of exactly 2 MB', async () => {
    vi.stubGlobal('fetch', async () => body(2 * 1024 * 1024));
    expect(await fetchFeedXml('https://x.example/feed')).not.toBeNull();
  });
});
