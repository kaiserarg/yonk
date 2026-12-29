import { AliasedInterval } from '../src/aliased.js';
import { Duration } from '../src/duration.js';

test('aliased', () => {
  expect(Duration.fromMillis(0).toHuman()).toBe('0ms');
  expect(new AliasedInterval(1).format()).toBe('T1');
});
