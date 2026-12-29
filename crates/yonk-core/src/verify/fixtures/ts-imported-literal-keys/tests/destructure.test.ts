import { Duration } from '../src/duration.js';
import { destructure } from '../src/destructure.js';

test('destructure', () => {
  expect(destructure(Duration.fromObject({ minutes: 5 }), 'minute')).toBe(5);
});
