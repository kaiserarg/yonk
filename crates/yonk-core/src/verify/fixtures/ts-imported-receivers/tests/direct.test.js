import { direct } from '../src/format.js';
import { Duration } from '../src/luxon.js';

test('direct', () => {
  expect(Duration.fromMillis(0).toHuman()).toBe('0ms');
  expect(direct(0)).toBe('T0');
});
