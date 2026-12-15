import greet from '../greet';

test('greet', () => {
  expect(greet('a')).toBe('hi a');
});
