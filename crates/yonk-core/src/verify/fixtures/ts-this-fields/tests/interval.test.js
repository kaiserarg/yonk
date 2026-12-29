import { Interval } from '../src/interval.js';
import { Duration } from '../src/duration.js';

test('interval', () => {
  expect(Duration.fromMillis(0).toHuman()).toBe('0ms');
  expect(new Interval(1).format()).toBe('T1');
});
