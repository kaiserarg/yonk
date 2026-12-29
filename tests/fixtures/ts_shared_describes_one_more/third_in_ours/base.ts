import { createQueue } from './queue';

describe('createQueue', () => {
  test('starts empty', () => {
    expect(createQueue().size).toBe(0);
  });

  test('grows on push', () => {
    const queue = createQueue();
    queue.push('a');
    expect(queue.size).toBe(1);
  });
});
