import { describe, expect, it } from 'vitest';
import { parseCsv } from '../csv.js';
import { createSheet } from './model.js';

const FACTOR = Number(process.env.SHEET_PERF_FACTOR ?? '1') || 1;

const generate = (rows: number, cols: number): string => {
  const lines: string[] = [];
  for (let r = 0; r < rows; r++) {
    const cells: string[] = [];
    for (let c = 0; c < cols; c++) {
      if (c >= 3 && (r * cols + c) % 10 === 0) cells.push(`"=SUM(A${r + 1}:C${r + 1})"`);
      else cells.push(String(((r * 31 + c * 7) % 1000) + 0.5));
    }
    lines.push(cells.join(','));
  }
  lines[0] = `${lines[0]},"=SUM(A:A)"`;
  return `${lines.join('\n')}\n`;
};

// Several full 10k-row builds per test take >5 s (vitest's default) on a slow CI runner.
describe('performance (10k × 26, ~10% formulas)', { timeout: 60_000 }, () => {
  const csv = generate(10_000, 26);

  // Best of several runs: a shared CI box adds scheduling noise that says nothing about the engine.
  const best = (runs: number, f: () => void): number => {
    let min = Number.POSITIVE_INFINITY;
    for (let i = 0; i < runs; i++) {
      const t0 = performance.now();
      f();
      min = Math.min(min, performance.now() - t0);
    }
    return min;
  };

  // Budgets are the spec's targets on a dev machine. A loaded CI runner is several times slower
  // across the board, so the budget also scales with a plain CSV parse of the same file timed in
  // this run: the engine must stay within a fixed multiple of that (≈4× and ≈0.1× measured on dev).
  parseCsv(csv);
  const parseMs = best(5, () => parseCsv(csv));

  it('parses and computes within budget', () => {
    createSheet(csv); // warm up the JIT like a second open would
    const ms = best(3, () => createSheet(csv));
    console.info(`createSheet 10k×26: ${ms.toFixed(1)} ms`);
    expect(createSheet(csv).size().rows).toBe(10_000);
    expect(ms).toBeLessThan(Math.max(200 * FACTOR, 10 * parseMs));
  });

  it('recalculates a single edit within budget', () => {
    const s = createSheet(csv);
    let changed = 0;
    let n = 0;
    const ms = best(5, () => {
      changed = s.set({ row: 5000, col: 0 }, String(12345 + n++)).length;
    });
    console.info(`single set: ${ms.toFixed(2)} ms, ${changed} cells changed`);
    expect(changed).toBeGreaterThan(1);
    expect(ms).toBeLessThan(Math.max(5 * FACTOR, 0.4 * parseMs));
  });

  it('round-trips unchanged', () => {
    expect(createSheet(csv).toCsv()).toBe(csv);
  });
});
