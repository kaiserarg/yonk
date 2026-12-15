import Duration from '../src/duration.js';

test('pick', () => {
  expect(Duration.fromObject({ days: 3 }).pick('day')).toBe(3);
});
