import { DateTime } from '../src/datetime.js';
import { Duration } from '../src/duration.js';

test('object', () => {
  expect(Duration.fromMillis(0).toHuman()).toBe('0ms');
  expect(DateTime.fromObject({ ms: 0 })).toBe('T0');
});
