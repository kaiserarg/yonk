import Duration from '../src/duration.js';

test('human', () => {
  expect(Duration.fromObject({ days: 1 }).toHuman()).toBe('1d');
});
