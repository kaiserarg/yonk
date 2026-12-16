import { ChildWrapper } from '../src/sub_child.js';

test('subclass', () => {
  expect(new ChildWrapper(1).format()).toBe('PT1');
});
