import { DateTime } from '../src/index.js';

test('iso', () => {
  expect(DateTime.fromMillis(0).toISO()).toBe('T0');
});
