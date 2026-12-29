import { aliased } from '../src/format.js';
import { Duration } from '../src/luxon.js';

test('aliased', () => {
  expect(Duration.fromMillis(0).toHuman()).toBe('0ms');
  expect(aliased(0)).toBe('T0');
});
