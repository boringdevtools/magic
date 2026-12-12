import { describe, expect, it } from 'vitest';
import {
  MAX_TEXT,
  parseQuickTodoFragment,
  resolveStream,
  todoTextWithLink,
} from './quick-todo-link';

describe('parseQuickTodoFragment', () => {
  it('reads all fields', () => {
    expect(
      parseQuickTodoFragment(
        '#text=Hi%20%26%20bye&url=https%3A%2F%2Fmail.x.com%2Fthreads%2F1&due=2026-12-24&stream=work',
      ),
    ).toEqual({
      text: 'Hi & bye',
      url: 'https://mail.x.com/threads/1',
      due: '2026-12-24',
      stream: 'work',
    });
  });
  it('returns empty values for an empty fragment', () => {
    expect(parseQuickTodoFragment('')).toEqual({ text: '', url: '', due: '', stream: '' });
    expect(parseQuickTodoFragment('#')).toEqual({ text: '', url: '', due: '', stream: '' });
  });
  it('drops non-http(s) urls', () => {
    for (const u of ['javascript:alert(1)', 'data:text/html,x', 'ftp://a.b', 'not a url']) {
      expect(parseQuickTodoFragment(`#url=${encodeURIComponent(u)}`).url).toBe('');
    }
    expect(parseQuickTodoFragment('#url=http%3A%2F%2Fa.b%2Fc').url).toBe('http://a.b/c');
  });
  it('drops invalid due dates', () => {
    expect(parseQuickTodoFragment('#due=2026-02-30').due).toBe('');
    expect(parseQuickTodoFragment('#due=tomorrow').due).toBe('');
    expect(parseQuickTodoFragment('#due=2026-2-3').due).toBe('');
  });
  it('trims and caps text', () => {
    expect(parseQuickTodoFragment('#text=%20%20a%20%20').text).toBe('a');
    expect(parseQuickTodoFragment(`#text=${'a'.repeat(MAX_TEXT + 50)}`).text).toHaveLength(
      MAX_TEXT,
    );
  });
  it('tolerates malformed escapes', () => {
    expect(parseQuickTodoFragment('#text=%E0%A4%A').text).toBe('');
  });
});

describe('resolveStream', () => {
  const inbox = '.kh/inbox.todos.md';
  const paths = [inbox, '.kh/Work.todos.md', '.kh/sub/home.todos.md'];
  it('matches a full path', () => {
    expect(resolveStream('.kh/Work.todos.md', paths, inbox)).toBe('.kh/Work.todos.md');
  });
  it('matches a name case-insensitively', () => {
    expect(resolveStream('work', paths, inbox)).toBe('.kh/Work.todos.md');
    expect(resolveStream('HOME', paths, inbox)).toBe('.kh/sub/home.todos.md');
  });
  it('falls back to inbox', () => {
    expect(resolveStream('', paths, inbox)).toBe(inbox);
    expect(resolveStream('nope', paths, inbox)).toBe(inbox);
  });
});

describe('todoTextWithLink', () => {
  it('appends a markdown link', () => {
    expect(todoTextWithLink('Reply', 'https://a.b/1')).toBe('[Reply](https://a.b/1)');
  });
  it('leaves text alone without a url', () => {
    expect(todoTextWithLink('Reply', '')).toBe('Reply');
  });
  it('escapes brackets and parens that would break the link', () => {
    expect(todoTextWithLink('a [b]', 'https://a.b/(x)')).toBe('[a \\[b\\]](https://a.b/%28x%29)');
  });
});
