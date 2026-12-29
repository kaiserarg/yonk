import { Duration } from '../src/duration.js';

test('iso', () => {
  expect(Duration.fromMillis(1).toISO()).toBe('PT1');
});
