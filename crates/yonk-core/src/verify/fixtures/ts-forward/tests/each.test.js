import { Duration } from '../src/duration.js';
import { inUnits } from '../src/each.js';

test('each unit', () => {
  expect(inUnits(new Duration(3600000), 'Hours')).toEqual([1]);
});
