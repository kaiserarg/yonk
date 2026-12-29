import { Duration } from '../src/duration.js';
import { mixed } from '../src/mixed.js';

test('mixed', () => {
  expect(mixed(Duration.fromObject({ hours: 2, days: 1 }), 'hour', 'days')).toBe(3);
});
