import { Duration } from '../src/luxon.js';

test('iso', () => {
  expect(Duration.fromMillis(1).toISO()).toBe('PT1');
});
