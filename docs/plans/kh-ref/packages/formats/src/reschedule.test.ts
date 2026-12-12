import { describe, expect, it } from 'vitest';
import {
  QUICK_DUE_OPTIONS,
  RESCHEDULE_OPTIONS,
  rescheduleDate,
  rescheduleDue,
  withDate,
} from './reschedule.js';

const at = (s: string) => new Date(`${s}T12:00:00`).getTime();

describe('rescheduleDate', () => {
  it('today is the local date, QUICK_DUE_OPTIONS lists it first', () => {
    expect(rescheduleDate('today', at('2026-12-31'))).toBe('2026-12-31');
    expect(QUICK_DUE_OPTIONS.map((o) => o.id)).toEqual([
      'today',
      'tomorrow',
      'saturday',
      'monday',
      'plus-2-weeks',
      'plus-4-weeks',
      'plus-12-weeks',
    ]);
  });

  it('tomorrow and day after, across month and year ends', () => {
    expect(rescheduleDate('tomorrow', at('2026-11-12'))).toBe('2026-11-13');
    expect(rescheduleDate('day-after', at('2026-11-30'))).toBe('2026-12-02');
    expect(rescheduleDate('tomorrow', at('2026-12-31'))).toBe('2027-01-01');
    expect(rescheduleDate('day-after', at('2028-02-28'))).toBe('2028-03-01');
  });

  it('next Saturday is strictly after today', () => {
    // 2026-11-13 is a Friday, 11-14 a Saturday, 11-15 a Sunday.
    expect(rescheduleDate('saturday', at('2026-11-13'))).toBe('2026-11-14');
    expect(rescheduleDate('saturday', at('2026-11-14'))).toBe('2026-11-21');
    expect(rescheduleDate('saturday', at('2026-11-15'))).toBe('2026-11-21');
  });

  it('next Monday is strictly after today', () => {
    expect(rescheduleDate('monday', at('2026-11-13'))).toBe('2026-11-16');
    expect(rescheduleDate('monday', at('2026-11-15'))).toBe('2026-11-16');
    expect(rescheduleDate('monday', at('2026-11-16'))).toBe('2026-11-23');
  });

  it('is stable across a DST change', () => {
    expect(rescheduleDate('monday', at('2026-11-01'))).toBe('2026-11-02');
    expect(rescheduleDate('day-after', at('2026-03-07'))).toBe('2026-03-09');
  });
});

describe('due building', () => {
  it('keeps time-of-day when present, date only otherwise', () => {
    expect(withDate({ dueTime: '15:00' }, '2026-11-20')).toEqual({
      date: '2026-11-20',
      time: '15:00',
    });
    expect(rescheduleDue({}, 'tomorrow', at('2026-11-12'))).toEqual({ date: '2026-11-13' });
    expect(rescheduleDue({ dueTime: '09:30' }, 'tomorrow', at('2026-11-12'))).toEqual({
      date: '2026-11-13',
      time: '09:30',
    });
  });

  it('exposes four quick options', () => {
    expect(RESCHEDULE_OPTIONS.map((o) => o.id)).toEqual([
      'tomorrow',
      'day-after',
      'saturday',
      'monday',
      'plus-2-weeks',
      'plus-4-weeks',
      'plus-12-weeks',
    ]);
    expect(RESCHEDULE_OPTIONS.slice(-3).map((o) => o.label)).toEqual([
      '+2 weeks',
      '+4 weeks',
      '+12 weeks',
    ]);
  });

  it('week offsets add 14/28/84 days, DST-safe', () => {
    expect(rescheduleDate('plus-2-weeks', at('2026-11-12'))).toBe('2026-11-26');
    expect(rescheduleDate('plus-4-weeks', at('2026-12-10'))).toBe('2027-01-07');
    expect(rescheduleDate('plus-12-weeks', at('2026-10-20'))).toBe('2027-01-12');
    // Spans the US fall-back (2026-11-01) and spring-forward (2026-03-08).
    expect(rescheduleDate('plus-4-weeks', at('2026-10-20'))).toBe('2026-11-17');
    expect(rescheduleDate('plus-12-weeks', at('2026-02-20'))).toBe('2026-05-15');
  });
});
