import { DateTime } from '../src/datetime.js';

test('json', () => {
  const a = DateTime.fromMillis(0);
  expect(a.diff(a).toHuman()).toBe('0ms');
  expect(JSON.stringify(a)).toBe('"T0"');
});
