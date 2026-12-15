const { unused } = require('../src/math');

test('unused', () => {
  expect(unused()).toBe(0);
});
