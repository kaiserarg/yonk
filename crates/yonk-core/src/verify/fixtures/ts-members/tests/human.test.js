import { DateTime } from '../src/index.js';

test('human', () => {
  const d = DateTime.fromMillis(7200000).diff(DateTime.fromMillis(0));
  expect(d.toHuman()).toBe('02h');
});
