import { Interval } from '../src/interval.js';
import { Duration } from '../src/duration.js';

test('same_name', () => {
  expect(Duration.fromMillis(0).toHuman()).toBe('0ms');
  expect(new Interval(1).summary()).toBe('[T1]');
});
