import * as idx from '../src/index';

test('calc', () => {
  expect(new idx.Calculator().sum([1, 2])).toBe(3);
});
