import { Other, Square } from '../src/shapes.js';

test('square', () => {
  expect(new Other()).toBeTruthy();
  expect(new Square().describe()).toBe('shape4');
});
