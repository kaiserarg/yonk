import { shout } from '../src/format.js';

test('shout', () => {
  expect(shout('a')).toBe('A');
});
