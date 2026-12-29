import { Duration } from '../src/duration.js';
import { aliased } from '../src/alias.js';

test('alias', () => {
  expect(aliased(Duration.fromObject({ minutes: 3 }), 'minute')).toBe(3);
});
