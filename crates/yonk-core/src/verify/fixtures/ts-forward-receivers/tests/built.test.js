import { lookup } from '../src/cache.js';

test('built', () => {
  const x = 'ours';
  lookup('h' + x);
});
