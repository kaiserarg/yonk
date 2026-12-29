import Duration from '../src/duration.js';

test('get', () => {
  expect(Duration.fromObject({ hours: 2 }).get('hour')).toBe(2);
});
