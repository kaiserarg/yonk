import { Duration } from '../src/barrel.js';

test('iso', () => {
  expect(Duration.fromMillis(1).toISO()).toBe('PT1');
});
