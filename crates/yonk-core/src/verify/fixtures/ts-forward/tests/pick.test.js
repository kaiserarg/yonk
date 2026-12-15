import { Duration } from '../src/duration.js';
import { pick } from '../src/lookup.js';

test('pick', () => {
  expect(pick(new Duration(86400000), 'toDays')).toBe(1);
});
