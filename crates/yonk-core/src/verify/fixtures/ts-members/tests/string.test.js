import { DateTime } from '../src/index.js';

test('string', () => {
  expect(`${DateTime.fromMillis(1)}`).toBe('T1');
});
