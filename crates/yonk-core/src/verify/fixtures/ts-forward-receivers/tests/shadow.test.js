import { f } from '../src/shadow.js';
import { Clock } from '../src/clock.js';

test('shadow', () => {
  const x = 'ours';
  f(new Clock(), 'h' + x);
});
