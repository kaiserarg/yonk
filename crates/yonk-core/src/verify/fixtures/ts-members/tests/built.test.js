import { DateTime, callBuilt } from '../src/index.js';

test('built', () => {
  expect(callBuilt(DateTime.fromMillis(0), 'ISO')).toBe('T0');
});
