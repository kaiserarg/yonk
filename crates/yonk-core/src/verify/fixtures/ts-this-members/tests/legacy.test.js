import { Legacy } from '../src/legacy.js';
import { Other } from '../src/shapes.js';

test('legacy', () => {
  expect(new Other()).toBeTruthy();
  expect(() => new Legacy().run()).toThrow();
});
