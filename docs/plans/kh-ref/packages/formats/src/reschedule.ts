import type { TodoDue, TodoItem } from './todos.js';

/** Whole-week offsets shared by every quick-due list (console chips, reschedule menus, mobile). */
export const WEEK_OFFSETS = [
  { id: 'plus-2-weeks', label: '+2 weeks', days: 14 },
  { id: 'plus-4-weeks', label: '+4 weeks', days: 28 },
  { id: 'plus-12-weeks', label: '+12 weeks', days: 84 },
] as const;

export type WeekOffsetId = (typeof WEEK_OFFSETS)[number]['id'];

export type RescheduleOption =
  | 'today'
  | 'tomorrow'
  | 'day-after'
  | 'saturday'
  | 'monday'
  | WeekOffsetId;

const weekOptions = WEEK_OFFSETS.map(({ id, label }) => ({ id, label }));

/** Console picker order: Today first. Mobile keeps RESCHEDULE_OPTIONS as is. */
export const QUICK_DUE_OPTIONS: { id: RescheduleOption; label: string }[] = [
  { id: 'today', label: 'Today' },
  { id: 'tomorrow', label: 'Tomorrow' },
  { id: 'saturday', label: 'Next Saturday' },
  { id: 'monday', label: 'Next Monday' },
  ...weekOptions,
];

export const RESCHEDULE_OPTIONS: { id: RescheduleOption; label: string }[] = [
  { id: 'tomorrow', label: 'Tomorrow' },
  { id: 'day-after', label: 'Day after tomorrow' },
  { id: 'saturday', label: 'Next Saturday' },
  { id: 'monday', label: 'Next Monday' },
  ...weekOptions,
];

const pad = (n: number) => String(n).padStart(2, '0');

// Calendar arithmetic through the local Date constructor, so DST shifts never move the day.
const addDays = (now: number, days: number): string => {
  const d = new Date(now);
  const t = new Date(d.getFullYear(), d.getMonth(), d.getDate() + days);
  return `${t.getFullYear()}-${pad(t.getMonth() + 1)}-${pad(t.getDate())}`;
};

/** Days until the next `weekday` (0 = Sunday) strictly after today: 1..7. */
const daysUntil = (now: number, weekday: number): number =>
  ((weekday - new Date(now).getDay() + 6) % 7) + 1;

export const weekOffsetDays = (id: WeekOffsetId): number =>
  WEEK_OFFSETS.find((w) => w.id === id)?.days ?? 0;

/** Date (YYYY-MM-DD, local) for a quick option, computed from the injected `now`. */
export const rescheduleDate = (option: RescheduleOption, now: number): string => {
  switch (option) {
    case 'today':
      return addDays(now, 0);
    case 'tomorrow':
      return addDays(now, 1);
    case 'day-after':
      return addDays(now, 2);
    case 'saturday':
      return addDays(now, daysUntil(now, 6));
    case 'monday':
      return addDays(now, daysUntil(now, 1));
    case 'plus-2-weeks':
    case 'plus-4-weeks':
    case 'plus-12-weeks':
      return addDays(now, weekOffsetDays(option));
  }
};

/** New due for `date`, keeping the item's time-of-day when it has one. */
export const withDate = (item: Pick<TodoItem, 'dueTime'>, date: string): TodoDue =>
  item.dueTime ? { date, time: item.dueTime } : { date };

export const rescheduleDue = (
  item: Pick<TodoItem, 'dueTime'>,
  option: RescheduleOption,
  now: number,
): TodoDue => withDate(item, rescheduleDate(option, now));
