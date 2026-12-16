import { viaFactory } from '../src/format.js';
import { Duration } from '../src/luxon.js';

test('viaFactory', () => {
  expect(Duration.fromMillis(0).toHuman()).toBe('0ms');
  expect(viaFactory(0)).toBe('T0');
});
