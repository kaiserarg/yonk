import { Money } from '../src/money';

test('add', () => {
  expect(new Money(1).add(new Money(2))).toBeTruthy();
});
