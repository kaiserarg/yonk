import { Duration } from '../src/duration.js';
import { applied } from '../src/lookup.js';

test('apply', () => {
  expect(applied(new Duration(86400000), 'toDays')).toBe(1);
});
