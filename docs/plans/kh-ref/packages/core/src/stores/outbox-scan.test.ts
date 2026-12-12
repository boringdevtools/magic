import '../db.js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { InMemoryGithubService } from '../services/github.service.memory.js';
import { getCoreStorage } from '../storage/adapter.js';
import { openLifeOsDb } from './idb-test-helper.js';

vi.mock('../services/github.service.js', async () => {
  const { InMemoryGithubService } = await import('../services/github.service.memory.js');
  return { githubService: new InMemoryGithubService() };
});

import { githubService } from '../services/github.service.js';
import { CACHE_TIMEOUT_MS, GithubFileStore } from './github-file.store.js';
import { githubProfileStore } from './github-profile.store.js';

const remote = githubService as unknown as InMemoryGithubService;
const FILE = 'a.md';

const repo = (full_name: string) => {
  const [owner, name] = full_name.split('/');
  return { full_name, name, owner: { login: owner }, default_branch: 'main' } as never;
};

const stores: GithubFileStore[] = [];
const device = () => {
  const s = new GithubFileStore();
  stores.push(s);
  return s;
};
const clearIdb = async () => {
  const db = await openLifeOsDb();
  await db.clear('files');
  await db.clear('trees');
  db.close();
};
const remoteText = (path = FILE) => remote.getFileContent('o', 'r', path).then((f) => f.content);
const scans = () => {
  const storage = getCoreStorage();
  return vi.spyOn(storage, 'listRecords');
};

/** Leaves a dirty record of FILE on disk, as a killed process with an unsent edit would. */
const unsentEditOnDisk = async (content: string) => {
  const killed = device();
  await killed.openFile(FILE);
  killed.updateFileContent(FILE, content);
  vi.spyOn(remote, 'saveFile').mockRejectedValueOnce(new TypeError('Failed to fetch'));
  await killed.saveFile(FILE);
  await killed.flushPendingWrites();
};

beforeEach(async () => {
  githubProfileStore.currentRepo.value = repo('o/r');
  remote.load({ [FILE]: 'a\n' }, []);
  await clearIdb();
});

afterEach(async () => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  for (const s of stores.splice(0)) await s.flushPendingWrites();
  await clearIdb();
});

describe('outbox disk scan', () => {
  it('scans the disk once over many runs', async () => {
    const s = device();
    const spy = scans();
    for (let i = 0; i < 10; i++) await s.flushOutbox();
    expect(spy.mock.calls.filter(([store]) => store === 'files')).toHaveLength(1);
  });

  it('still pushes edits made after the scan', async () => {
    const s = device();
    await s.flushOutbox();
    await s.openFile(FILE);
    s.updateFileContent(FILE, 'later\n');
    await s.flushOutbox();
    expect(await remoteText()).toBe('later\n');
    expect(s.dirtyFiles.value.size).toBe(0);
  });

  it('pushes a dirty record of the previous process on the first run (regression)', async () => {
    await unsentEditOnDisk('unsent\n');
    expect(await remoteText()).toBe('a\n');
    const restarted = device();
    await restarted.flushOutbox();
    expect(await remoteText()).toBe('unsent\n');
  });

  it('scans again on the next run after a failed scan, and pushes what memory holds', async () => {
    await unsentEditOnDisk('unsent\n');
    const s = device();
    const spy = scans().mockRejectedValueOnce(new Error('disk locked'));
    await s.flushOutbox();
    expect(spy).toHaveBeenCalledTimes(1);
    expect(await remoteText()).toBe('a\n');
    await s.flushOutbox();
    expect(spy).toHaveBeenCalledTimes(2);
    expect(await remoteText()).toBe('unsent\n');
  });

  it('treats a scan that times out as failed, not as empty', async () => {
    await unsentEditOnDisk('unsent\n');
    const s = device();
    const storage = getCoreStorage();
    const real = storage.listRecords.bind(storage);
    const spy = vi
      .spyOn(storage, 'listRecords')
      .mockImplementationOnce(() => new Promise(() => {}))
      .mockImplementation(real);
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const run = s.flushOutbox();
    await vi.advanceTimersByTimeAsync(CACHE_TIMEOUT_MS + 1);
    await run;
    vi.useRealTimers();
    expect(await remoteText()).toBe('a\n');
    await s.flushOutbox();
    expect(spy).toHaveBeenCalledTimes(2);
    expect(await remoteText()).toBe('unsent\n');
  });

  it('treats a dirty record whose read times out as not scanned', async () => {
    await unsentEditOnDisk('unsent\n');
    const s = device();
    const storage = getCoreStorage();
    const real = storage.getRecord.bind(storage);
    vi.spyOn(storage, 'getRecord')
      .mockImplementationOnce(() => new Promise(() => {}))
      .mockImplementation(real);
    const spy = scans();
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const run = s.flushOutbox();
    await vi.advanceTimersByTimeAsync(CACHE_TIMEOUT_MS + 1);
    await run;
    vi.useRealTimers();
    await s.flushOutbox();
    expect(spy).toHaveBeenCalledTimes(2);
    expect(await remoteText()).toBe('unsent\n');
  });

  it('scans again after a repo switch', async () => {
    const s = device();
    const spy = scans();
    await s.flushOutbox();
    githubProfileStore.currentRepo.value = repo('o/other');
    remote.load({}, []);
    await s.loadTree().catch(() => undefined);
    await s.flushOutbox();
    githubProfileStore.currentRepo.value = repo('o/r');
    await s.loadTree().catch(() => undefined);
    await s.flushOutbox();
    expect(spy.mock.calls.filter(([store]) => store === 'files')).toHaveLength(3);
  });
});
