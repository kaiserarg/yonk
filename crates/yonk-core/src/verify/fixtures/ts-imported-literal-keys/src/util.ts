// Exported but never called in this file: its evidence must still be scanned.
export function normalizeUnit(unit: string): string {
  const normalized = {
    hour: 'hours',
    hours: 'hours',
    minute: 'minutes',
    minutes: 'minutes',
  }[unit ? unit.toLowerCase() : unit];
  return normalized || 'hours';
}
