import { Duration } from '../src/duration.js';
import { viaBarrel } from '../src/via_barrel.js';

test('barrel', () => {
  expect(viaBarrel(Duration.fromObject({ hours: 4 }), 'hour')).toBe(4);
});
