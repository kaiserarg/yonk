import { DateTime } from '../src/datetime.js';
import { Duration } from '../src/luxon.js';
import { shadowed } from '../src/shadow.js';

test('shadowed', () => {
  expect(Duration.fromMillis(0).toHuman()).toBe('0ms');
  expect(shadowed(0, DateTime)).toBe('T0');
});
