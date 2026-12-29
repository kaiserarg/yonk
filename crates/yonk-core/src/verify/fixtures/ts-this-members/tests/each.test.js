import { Circle, Other } from '../src/shapes.js';

test('each', () => {
  expect(new Other()).toBeTruthy();
  expect(new Circle().each([])).toEqual([]);
});
