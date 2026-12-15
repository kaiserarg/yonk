import { DateTime } from '../src/datetime.js';
import { Duration } from '../src/duration.js';

test('factory', () => {
  expect(Duration.fromMillis(0).toHuman()).toBe('0ms');
  expect(DateTime.fromFactory(0)).toBe('T0');
});
