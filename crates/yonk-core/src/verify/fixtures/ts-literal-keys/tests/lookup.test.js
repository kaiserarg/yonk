import Duration from '../src/duration.js';

test('lookup', () => {
  expect(Duration.fromObject({ hours: 2 }).lookup('h')).toBe(2);
});
