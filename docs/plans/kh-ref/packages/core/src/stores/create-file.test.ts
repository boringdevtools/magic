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
import { GithubFileStore } from './github-file.store.js';
import { githubProfileStore } from './github-profile.store.js';

const remote = githubService as unknown as InMemoryGithubService;
const NEW = 'new.md';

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
const remoteHas = async (path: string) =>
  remote.getFileContent('o', 'r', path).then(
    (f) => f.content,
    () => null,
  );

/** Holds every remote PUT until `release` is called. */
const gatePuts = () => {
  let release = () => {};
  const gate = new Promise<void>((r) => {
    release = r;
  });
  const real = remote.saveFile.bind(remote);
  const spy = vi.spyOn(remote, 'saveFile').mockImplementation(async (...args) => {
    await gate;
    return real(...args);
  });
  return { spy, release };
};

/** Settles to 'pending' when `p` has not resolved after the event loop drained a few times. */
const state = async (p: Promise<unknown>) => {
  let done = false;
  void p.then(() => {
    done = true;
  });
  for (let i = 0; i < 5; i++) await new Promise((r) => setTimeout(r, 10));
  return done ? 'resolved' : 'pending';
};

beforeEach(async () => {
  githubProfileStore.currentRepo.value = {
    full_name: 'o/r',
    name: 'r',
    owner: { login: 'o' },
    default_branch: 'main',
  } as never;
  remote.load({ 'a.md': 'a\n' }, []);
  await clearIdb();
});

afterEach(async () => {
  vi.restoreAllMocks();
  for (const s of stores.splice(0)) await s.flushPendingWrites();
  await clearIdb();
});

describe("createFile { push: 'defer' }", () => {
  it('returns after the disk write, without waiting for GitHub', async () => {
    const { spy, release } = gatePuts();
    const s = device();
    await s.loadTree();

    expect(await state(s.createFile(NEW, 'draft\n', { push: 'defer' }))).toBe('resolved');
    expect(spy).not.toHaveBeenCalled();
    expect(s.openFiles.value[NEW]?.content).toBe('draft\n');
    expect(s.tree.value.find((t) => t.path === NEW)?.sha).toBe('');
    expect(s.dirtyFiles.value.has(NEW)).toBe(true);

    const db = await openLifeOsDb();
    const rec = await db.get('files', `o/r:${NEW}`);
    const tree = await db.get('trees', 'tree:o/r ');
    db.close();
    expect(rec).toMatchObject({ content: 'draft\n', sha: '', dirty: true });
    expect(tree.some((t: { path: string; sha: string }) => t.path === NEW && t.sha === '')).toBe(
      true,
    );
    release();
  });

  it('is pushed by the outbox of the next process (kill and restart)', async () => {
    const killed = device();
    await killed.loadTree();
    const put = vi.spyOn(remote, 'saveFile');
    await killed.createFile(NEW, 'draft\n', { push: 'defer' });
    expect(put).not.toHaveBeenCalled();
    put.mockRestore();

    const restarted = device();
    await restarted.flushOutbox();
    expect(await remoteHas(NEW)).toBe('draft\n');
    expect(restarted.dirtyFiles.value.has(NEW)).toBe(false);
  });

  it('waits for the push when the record could not be written', async () => {
    const s = device();
    await s.loadTree();
    const storage = getCoreStorage();
    const realPut = storage.putRecord.bind(storage);
    vi.spyOn(storage, 'putRecord').mockImplementation(async (store, key, value) => {
      if (store === 'files' && key === `o/r:${NEW}`) throw new Error('disk full');
      return realPut(store, key, value);
    });
    const { spy, release } = gatePuts();

    const creating = s.createFile(NEW, 'draft\n', { push: 'defer' });
    expect(await state(creating)).toBe('pending');
    expect(spy).toHaveBeenCalled();
    release();
    await creating;
    expect(await remoteHas(NEW)).toBe('draft\n');
  });
});

describe('createFile default (console)', () => {
  it('still waits for the push', async () => {
    const s = device();
    await s.loadTree();
    const { release } = gatePuts();
    const creating = s.createFile(NEW, 'draft\n');
    expect(await state(creating)).toBe('pending');
    release();
    await creating;
    expect(await remoteHas(NEW)).toBe('draft\n');
    expect(s.dirtyFiles.value.has(NEW)).toBe(false);
  });

  it('leaves the path dirty after a failed push (ideas-files relies on it)', async () => {
    const s = device();
    await s.loadTree();
    vi.spyOn(remote, 'saveFile').mockRejectedValue(new Error('offline'));
    await s.createFile(NEW, 'draft\n');
    expect(s.dirtyFiles.value.has(NEW)).toBe(true);
    expect(await remoteHas(NEW)).toBeNull();
  });
});
