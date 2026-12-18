import { lookupStore } from '../src/store.js';

test('store', () => {
  const x = 'ours';
  lookupStore('h' + x);
});
