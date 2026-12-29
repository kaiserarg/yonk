import { Duration } from '../src/duration.js';
import { relayed } from '../src/lookup.js';

test('relay', () => {
  expect(relayed(new Duration(86400000), 'toDays')).toBe(1);
});
