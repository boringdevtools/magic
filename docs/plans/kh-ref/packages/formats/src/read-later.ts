import { type SafeUrl, toSafeUrl } from './safe-url.js';

export interface ReadItLaterItem {
  id: string;
  /** `null` when the stored value is not an http(s) URL; the entry is kept, just not linked. */
  url: SafeUrl | null;
  status: 'read' | 'new';
  name: string;
  tags: string[];
  /** Written on device when the page was saved. */
  summary?: string;
  readMinutes?: number;
  createdAt: number;
  updatedAt: number;
}

export interface ReadItLaterConfig {
  items: ReadItLaterItem[];
}

export const DEFAULT_CONFIG: ReadItLaterConfig = {
  items: [],
};

// `undefined` too: the console hands a widget its file's content before the file has loaded.
export const parseReadItLater = (content: string | undefined): ReadItLaterConfig => {
  if (!content?.trim()) return { items: [] };
  try {
    const parsed = JSON.parse(content);
    const items: ReadItLaterItem[] = Array.isArray(parsed.items) ? parsed.items : [];
    let unsafe = 0;
    const safe = items.map((item) => {
      const url = toSafeUrl(item?.url);
      if (url === null && item?.url) unsafe++;
      return { ...item, url };
    });
    if (unsafe > 0) console.warn(`[read-later] ${unsafe} item(s) with a non-http(s) link unlinked`);
    return { items: safe };
  } catch (e) {
    console.warn('[read-later] Failed to parse read it later config', e);
    return { items: [] };
  }
};

export const serializeReadItLater = (config: ReadItLaterConfig): string => {
  return JSON.stringify(config, null, 2);
};

export const markAsRead = (
  config: ReadItLaterConfig,
  id: string,
  now = Date.now(),
): ReadItLaterConfig => {
  const items = config.items.map((item) => {
    if (item.id === id) {
      return { ...item, status: 'read' as const, updatedAt: now };
    }
    return item;
  });
  return { ...config, items };
};

export const markAsNew = (config: ReadItLaterConfig, id: string): ReadItLaterConfig => {
  const items = config.items.map((item) => {
    if (item.id === id) {
      return { ...item, status: 'new' as const, updatedAt: Date.now() };
    }
    return item;
  });
  return { ...config, items };
};

export const deleteItem = (config: ReadItLaterConfig, id: string): ReadItLaterConfig => {
  const items = config.items.filter((item) => item.id !== id);
  return { ...config, items };
};

export const deleteAllRead = (config: ReadItLaterConfig): ReadItLaterConfig => {
  const items = config.items.filter((item) => item.status !== 'read');
  return { ...config, items };
};

/** Every item gone, unread ones included. */
export const deleteAll = (config: ReadItLaterConfig): ReadItLaterConfig => ({
  ...config,
  items: [],
});

/**
 * The list about to be changed. Unlike `parseReadItLater`, a file that is not valid JSON throws
 * rather than reading as empty, so a write never replaces a list it could not read.
 */
export const parseReadItLaterForWrite = (content: string): ReadItLaterConfig => {
  if (!content.trim()) return { items: [] };
  let parsed: unknown;
  try {
    parsed = JSON.parse(content);
  } catch {
    throw new Error('The read-later list is not valid JSON — fix it in the console first');
  }
  const items = (parsed as { items?: unknown } | null)?.items;
  return { items: Array.isArray(items) ? items : [] };
};

/** Marks one item read, in the file's text. */
export const markReadItLaterRead = (content: string, id: string, now = Date.now()): string => {
  const config = parseReadItLaterForWrite(content);
  if (!config.items.some((item) => item.id === id)) {
    throw new Error('That item is no longer on the list');
  }
  return serializeReadItLater(markAsRead(config, id, now));
};
