import { Duration } from '../src/duration.js';
import { inUnit } from '../src/human.js';

test('in unit', () => {
  expect(inUnit(new Duration(3600000), 'Hours')).toBe(1);
});
