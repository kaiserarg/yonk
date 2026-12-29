import { Money } from '../src/money';

test('scale', () => {
  expect(new Money(1).scale(2).describe()).toBe('money01');
});
