import { Square } from '../src/shapes.js';

test('label', () => {
  expect(new Square().label()).toBe('shape');
});
