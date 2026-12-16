import { Duration } from '../src/duration.js';
import { direct } from '../src/direct.js';

test('direct', () => {
  expect(direct(Duration.fromObject({ hours: 2 }), 'hour')).toBe(2);
});
