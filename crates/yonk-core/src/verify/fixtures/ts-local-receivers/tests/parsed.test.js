import { DateTime } from '../src/datetime.js';
import { Duration } from '../src/duration.js';

test('parsed', () => {
  expect(Duration.fromMillis(0).toHuman()).toBe('0ms');
  expect(DateTime.fromParsed('0')).toBe('T0');
});
