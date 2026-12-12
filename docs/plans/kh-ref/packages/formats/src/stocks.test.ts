import { describe, expect, it } from 'vitest';
import { aggregateByPeriod, buildPeriodForecast, parseStocks, projectYearEnd } from './stocks.js';

const FILE = [
  'timestamp,current value,invest',
  '2026-01-10,1000,1000',
  '2026-02-10,1100,',
  '2026-03-10,1300,200',
].join('\n');

describe('buildPeriodForecast', () => {
  const monthly = aggregateByPeriod(parseStocks(FILE), 'monthly');

  it('projects the months left in the injected current year', () => {
    const f = buildPeriodForecast(monthly, 'monthly', new Date(2026, 3, 1));
    expect(f?.forecastPoints.map((p) => p.relativeLabel)).toEqual([
      'M5/2026',
      'M6/2026',
      'M7/2026',
      'M8/2026',
      'M9/2026',
      'M10/2026',
      'M11/2026',
      'M12/2026',
    ]);
    expect(f?.periodsRemaining).toBe(8);
  });

  it('projects the next two years for yearly data', () => {
    const yearly = aggregateByPeriod(
      parseStocks('timestamp,current value,invest\n2024-06-01,100,100\n2025-06-01,150,'),
      'yearly',
    );
    const f = buildPeriodForecast(yearly, 'yearly', new Date(2026, 0, 1));
    expect(f?.forecastPoints.map((p) => p.label)).toEqual(['2027', '2028']);
  });

  it('returns null below two periods', () => {
    expect(buildPeriodForecast(monthly.slice(0, 1), 'monthly', new Date(2026, 3, 1))).toBeNull();
  });
});

describe('projectYearEnd', () => {
  const d = (s: string) => new Date(`${s}T00:00:00`);
  const entries = [
    { timestamp: d('2025-12-01'), value: 1000, invest: 1000 },
    { timestamp: d('2026-03-01'), value: 1100, invest: 0 },
    { timestamp: d('2026-06-01'), value: 1100 + 500, invest: 500 }, // deposit, no growth
    { timestamp: d('2026-09-01'), value: 1760, invest: 0 }, // +10%
  ];
  const now = d('2026-09-01');

  it('does not depend on the period (same entries, same result)', () => {
    expect(projectYearEnd(entries, now)).toEqual(projectYearEnd([...entries], now));
  });

  it('compounds trailing-6-month market growth, ignoring deposits, to Dec 31', () => {
    const p = projectYearEnd(entries, now);
    // window baseline = 2026-03-01 (1100); growth factor = 1.0 * 1.1 = 1.1 over 184 days
    const days = (d('2026-09-01').getTime() - d('2026-03-01').getTime()) / 86_400_000;
    const rem = (new Date(2026, 11, 31).getTime() - now.getTime()) / 86_400_000;
    expect(p?.yearEndValue).toBeCloseTo(1760 * 1.1 ** (rem / days), 6);
    expect(p?.yearEndProfit).toBeCloseTo((p?.yearEndValue ?? 0) - 1500, 6);
  });

  it('is null below two points', () => {
    expect(projectYearEnd(entries.slice(0, 1), now)).toBeNull();
    expect(projectYearEnd([], now)).toBeNull();
  });
});
