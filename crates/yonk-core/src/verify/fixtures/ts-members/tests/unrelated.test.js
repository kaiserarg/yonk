import { plainHelper } from '../src/util.js';

// Says `toISO` and `toHuman` but never reaches a class.
test('unrelated', () => {
  const o = { toISO: () => 1, toHuman: () => 2 };
  expect(o.toISO() + o.toHuman() + plainHelper()).toBe(5);
});
