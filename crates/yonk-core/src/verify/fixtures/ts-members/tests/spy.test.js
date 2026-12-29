import { Duration } from '../src/index.js';

test('spy', () => {
  const d = Duration.fromMillis(1);
  vi.spyOn(d, 'span');
  expect(d.span()).toBe(2);
});
