import { Duration } from '../src/duration.js';
import { wrapped } from '../src/lookup.js';

test('wrap', () => {
  expect(wrapped(new Duration(86400000), 'toDays')).toBe(1);
});
