import '../db.js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { InMemoryGithubService } from '../services/github.service.memory.js';
import { openLifeOsDb } from './idb-test-helper.js';

vi.mock('../services/github.service.js', async () => {
  const { InMemoryGithubService } = await import('../services/github.service.memory.js');
  return { githubService: new InMemoryGithubService() };
});

import { githubService } from '../services/github.service.js';
import { GithubFileStore, type RevalidateOnOpen } from './github-file.store.js';
import { githubProfileStore } from './github-profile.store.js';

const remote = githubService as unknown as InMemoryGithubService;
const FILE = 'a.md';
const repo = { full_name: 'o/r', name: 'r', owner: { login: 'o' }, default_branch: 'main' };

const stores: GithubFileStore[] = [];
const device = (mode?: RevalidateOnOpen) => {
  const s = new GithubFileStore();
  if (mode) s.revalidateOnOpen = mode;
  stores.push(s);
  return s;
};
const clearIdb = async () => {
  const db = await openLifeOsDb();
  await db.clear('files');
  await db.clear('trees');
  db.close();
};
const content = (s: GithubFileStore) => s.openFiles.value[FILE]?.content;

/** A previous process opened FILE: its record and the tree are on disk. */
const cachedByEarlierProcess = async () => {
  const earlier = device();
  await earlier.loadTree();
  await earlier.openFile(FILE);
  await earlier.flushPendingWrites();
};

/** Another device pushes an edit of FILE. */
const pushElsewhere = async (text: string) => {
  const { sha } = await remote.getFileContent('o', 'r', FILE);
  await remote.saveFile('o', 'r', FILE, text, 'edit', sha);
};

beforeEach(async () => {
  githubProfileStore.currentRepo.value = repo as never;
  remote.load({ [FILE]: 'a\n' }, []);
  await clearIdb();
  await cachedByEarlierProcess();
});

afterEach(async () => {
  vi.restoreAllMocks();
  for (const s of stores.splice(0)) await s.flushPendingWrites();
  await clearIdb();
});

describe("revalidateOnOpen: 'when-stale'", () => {
  it('opens a clean record at the tree sha without a GET', async () => {
    const s = device('when-stale');
    await s.loadTree();
    const gets = vi.spyOn(remote, 'getFileContent');
    await s.openFile(FILE);
    expect(gets).not.toHaveBeenCalled();
    expect(content(s)).toBe('a\n');
    expect(s.activeFile.value).toBe(FILE);
  });

  it('fetches when the record sha differs from the tree sha', async () => {
    await pushElsewhere('b\n');
    const s = device('when-stale');
    await s.loadTree();
    const gets = vi.spyOn(remote, 'getFileContent');
    await s.openFile(FILE);
    expect(gets).toHaveBeenCalledTimes(1);
    expect(content(s)).toBe('b\n');
  });

  it('fetches for a dirty record', async () => {
    const killed = device();
    await killed.openFile(FILE);
    killed.updateFileContent(FILE, 'unsent\n');
    await killed.flushPendingWrites();
    const s = device('when-stale');
    await s.loadTree();
    const gets = vi.spyOn(remote, 'getFileContent');
    await s.openFile(FILE);
    expect(gets).toHaveBeenCalledTimes(1);
    expect(content(s)).toBe('unsent\n');
    expect(s.dirtyFiles.value.has(FILE)).toBe(true);
  });

  it('updates a file opened against a stale cached tree on the next sync (regression)', async () => {
    await pushElsewhere('b\n');
    const s = device('when-stale');
    // Offline launch: the tree stays the cached one, which lists the old sha.
    vi.spyOn(remote, 'getHeadSha').mockRejectedValueOnce(new TypeError('Failed to fetch'));
    await s.loadTree();
    const gets = vi.spyOn(remote, 'getFileContent');
    await s.openFile(FILE);
    expect(gets).not.toHaveBeenCalled();
    expect(content(s)).toBe('a\n');
    expect(await s.syncNow()).toBe('synced');
    expect(content(s)).toBe('b\n');
  });

  it('updates a file opened during the tree load once the load lists a new sha (regression)', async () => {
    await pushElsewhere('b\n');
    const s = device('when-stale');
    let release: () => void = () => {};
    const listed = new Promise<void>((resolve) => {
      release = resolve;
    });
    const fetchTree = remote.fetchRepoTree.bind(remote);
    vi.spyOn(remote, 'fetchRepoTree').mockImplementationOnce(async (...args) => {
      await listed;
      return fetchTree(...args);
    });
    const load = s.loadTree();
    await vi.waitFor(() => expect(s.tree.value.length).toBeGreaterThan(0));
    const gets = vi.spyOn(remote, 'getFileContent');
    await s.openFile(FILE);
    expect(gets).not.toHaveBeenCalled();
    expect(content(s)).toBe('a\n');
    release();
    await load;
    expect(content(s)).toBe('b\n');
    // The head is recorded, so a sync has nothing left to do.
    expect(await s.syncNow()).toBe('unchanged');
  });

  it('retries on the next sync when the tree load could not update an open file', async () => {
    const s = device('when-stale');
    await s.loadTree();
    await s.openFile(FILE);
    await pushElsewhere('b\n');
    vi.spyOn(remote, 'getBlobBytes').mockRejectedValueOnce(new TypeError('Failed to fetch'));
    await s.loadTree();
    expect(content(s)).toBe('a\n');
    expect(await s.syncNow()).toBe('synced');
    expect(content(s)).toBe('b\n');
  });
});

describe("revalidateOnOpen: 'always' (default)", () => {
  it('is the default and fetches on every open (console regression)', async () => {
    const s = device();
    expect(s.revalidateOnOpen).toBe('always');
    await s.loadTree();
    const gets = vi.spyOn(remote, 'getFileContent');
    await s.openFile(FILE);
    expect(gets).toHaveBeenCalledTimes(1);
  });
});
