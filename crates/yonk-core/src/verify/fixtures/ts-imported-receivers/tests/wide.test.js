import { wide } from '../src/format.js';
import { Duration } from '../src/luxon.js';

test('wide', () => {
  expect(Duration.fromMillis(0).toHuman()).toBe('0ms');
  expect(wide(0)).toBe('W0');
});
