import { WholeWrapper } from '../src/whole_target.js';
import { Duration } from '../src/duration.js';

test('whole_target', () => {
  expect(Duration.fromMillis(0).toHuman()).toBe('0ms');
  expect(new WholeWrapper().format()).toBe('W');
});
