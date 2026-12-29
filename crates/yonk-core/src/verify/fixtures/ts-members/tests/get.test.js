import { Duration } from '../src/index.js';

test('get', () => {
  expect(Duration.fromMillis(3600000).get('HOURS')).toBe(1);
});
