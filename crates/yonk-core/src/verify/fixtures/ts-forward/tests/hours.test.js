import { Duration } from '../src/duration.js';

test('hours', () => {
  expect(new Duration(3600000).toHours()).toBe(1);
});
