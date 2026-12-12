import { type SafeUrl, toSafeUrl } from './safe-url.js';

export interface RssFeedConfig {
  id: string;
  url: string;
  xml?: string;
  /** Item keys (guid, else link) already read. */
  read: string[];
}

export interface RssConfig {
  feedOptions: RssFeedConfig[];
  readLater: string[];
}

export interface RssItem {
  title: string;
  /** `null` when the feed gave no http(s) link; the title is then shown as text. */
  link: SafeUrl | null;
  guid: string;
  description?: string;
  pubDate?: string;
  /** Link to the comments page. */
  comments?: SafeUrl | null;
}

export const DEFAULT_RSS_CONFIG: RssConfig = { feedOptions: [], readLater: [] };

const strings = (v: unknown): string[] =>
  Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : [];

/** Hand-edited or older files miss fields; a feed without `read` used to throw on the first tap. */
function toFeedConfig(raw: unknown): RssFeedConfig[] {
  if (!raw || typeof raw !== 'object') return [];
  const f = raw as Partial<Record<keyof RssFeedConfig, unknown>>;
  if (typeof f.url !== 'string') return [];
  const id = typeof f.id === 'string' && f.id ? f.id : f.url;
  return [{ ...f, id, url: f.url, read: strings(f.read) } as RssFeedConfig];
}

export const parseRssConfig = (content: string): RssConfig => {
  if (!content || !content.trim()) return DEFAULT_RSS_CONFIG;
  try {
    const parsed = JSON.parse(content);
    return {
      feedOptions: Array.isArray(parsed?.feedOptions)
        ? parsed.feedOptions.flatMap(toFeedConfig)
        : [],
      readLater: Array.isArray(parsed?.readLater) ? parsed.readLater : [],
    };
  } catch {
    return DEFAULT_RSS_CONFIG;
  }
};

export const serializeRssConfig = (config: RssConfig): string => JSON.stringify(config, null, 2);

export const markRssItemRead = (config: RssConfig, feedId: string, key: string): RssConfig => {
  const index = config.feedOptions.findIndex((f) => f.id === feedId);
  const feed = config.feedOptions[index];
  if (!feed || feed.read.includes(key)) return config;
  const feedOptions = [...config.feedOptions];
  feedOptions[index] = { ...feed, read: [...feed.read, key] };
  return { ...config, feedOptions };
};

/** The id is injected so callers (and tests) stay deterministic. */
export const addRssFeed = (config: RssConfig, url: string, id: string): RssConfig => ({
  ...config,
  feedOptions: [...config.feedOptions, { id, url, read: [], xml: '' }],
});

export const removeRssFeed = (config: RssConfig, feedId: string): RssConfig => ({
  ...config,
  feedOptions: config.feedOptions.filter((f) => f.id !== feedId),
});

// ─── Feed XML (RSS 2.0 and Atom), DOM-free so it runs in React Native ───────────────────────

const ENTITIES: Record<string, string> = { amp: '&', lt: '<', gt: '>', quot: '"', apos: "'" };

const decodeEntities = (text: string): string =>
  text.replace(/&(?:#(\d+)|#x([0-9a-f]+)|(\w+));/gi, (whole, dec, hex, name) => {
    if (dec || hex) {
      const code = dec ? Number.parseInt(dec, 10) : Number.parseInt(hex, 16);
      try {
        return String.fromCodePoint(code);
      } catch {
        return whole;
      }
    }
    return ENTITIES[name.toLowerCase()] ?? whole;
  });

/** CDATA is literal; only text outside it carries entities. */
const decodeText = (raw: string): string => {
  let out = '';
  let last = 0;
  for (const m of raw.matchAll(/<!\[CDATA\[([\s\S]*?)\]\]>/g)) {
    out += decodeEntities(raw.slice(last, m.index));
    out += m[1];
    last = (m.index ?? 0) + m[0].length;
  }
  return (out + decodeEntities(raw.slice(last))).trim();
};

const escapeRe = (s: string): string => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

const tagText = (block: string, name: string): string => {
  const re = new RegExp(`<${escapeRe(name)}(?:\\s[^>]*)?>([\\s\\S]*?)</${escapeRe(name)}>`, 'i');
  const m = re.exec(block);
  return m?.[1] === undefined ? '' : decodeText(m[1]);
};

const attr = (tag: string, name: string): string => {
  const m = new RegExp(`\\s${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)')`, 'i').exec(tag);
  return decodeEntities(m?.[1] ?? m?.[2] ?? '');
};

/** RSS `<link>text</link>`, or an Atom `<link href>` (the alternate one when there are several). */
const linkOf = (block: string): string => {
  const tags = [...block.matchAll(/<link(\s[^>]*?)?(?:\/>|>([\s\S]*?)<\/link>)/gi)];
  const hrefs = tags.map((m) => ({ href: attr(m[0], 'href'), rel: attr(m[0], 'rel') }));
  const alt = hrefs.find((h) => h.href && (h.rel === '' || h.rel === 'alternate'));
  if (alt) return alt.href;
  for (const m of tags) {
    const text = m[2] === undefined ? '' : decodeText(m[2]);
    if (text) return text;
  }
  return '';
};

/**
 * Linear scan, not a regex: a lazy `[\s\S]*?` over unclosed `<item>` input backtracks
 * quadratically. An open tag with no closing tag ends the scan, since no later one can close it.
 */
const itemBlocks = (xml: string): { start: number; body: string }[] => {
  const lower = xml.toLowerCase();
  const open = /<(item|entry)(?=[\s>])/gi;
  const blocks: { start: number; body: string }[] = [];
  let m = open.exec(xml);
  while (m) {
    const tagEnd = xml.indexOf('>', m.index);
    if (tagEnd === -1) break;
    const closeAt = lower.indexOf(`</${(m[1] ?? '').toLowerCase()}>`, tagEnd);
    if (closeAt === -1) break;
    blocks.push({ start: m.index, body: xml.slice(tagEnd + 1, closeAt) });
    const next = closeAt + 1;
    open.lastIndex = next;
    m = open.exec(xml);
  }
  return blocks;
};

const stripTags = (text: string): string => {
  let out = '';
  let i = 0;
  while (i < text.length) {
    const lt = text.indexOf('<', i);
    if (lt === -1) return out + text.slice(i);
    out += text.slice(i, lt);
    const gt = text.indexOf('>', lt);
    if (gt === -1) return out; // a dangling `<` swallows the rest, as a browser would
    i = gt + 1;
  }
  return out;
};

const DESCRIPTION_MAX = 500;

/**
 * Feed descriptions are rendered as text. Entity decoding can re-create markup (`&lt;img&gt;`,
 * double-encoded input), so tags are stripped on both sides of a second decode and any `<` left
 * over is dropped.
 */
export const toPlainText = (decoded: string): string =>
  stripTags(decodeEntities(stripTags(decoded)))
    .replace(/</g, '')
    .replace(/\s+/g, ' ')
    .trim()
    .slice(0, DESCRIPTION_MAX);

export const parseFeedXml = (xml: string): { title: string; items: RssItem[] } => {
  if (!xml) return { title: '', items: [] };
  const blocks = itemBlocks(xml);
  const head = blocks[0] ? xml.slice(0, blocks[0].start) : xml;
  const items = blocks.map(({ body: block }): RssItem => {
    const link = linkOf(block);
    return {
      title: tagText(block, 'title') || 'No Title',
      link: toSafeUrl(link),
      guid: tagText(block, 'guid') || tagText(block, 'id') || link,
      description: toPlainText(tagText(block, 'description') || tagText(block, 'summary')),
      pubDate:
        tagText(block, 'pubDate') || tagText(block, 'updated') || tagText(block, 'published'),
      comments: toSafeUrl(tagText(block, 'comments')),
    };
  });
  return { title: tagText(head, 'title'), items };
};
