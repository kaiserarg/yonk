import { Widget } from '../src/widget.js';
import { Other } from '../src/shapes.js';

test('widget', () => {
  expect(new Other()).toBeTruthy();
  expect(typeof Widget.prototype.draw).toBe('function');
});
