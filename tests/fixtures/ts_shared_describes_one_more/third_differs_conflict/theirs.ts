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

describe('Draining', () => {
  const queue = createQueue(['a', 'b']);

  test('returns every pending item', () => {
    expect(queue.drain()).toEqual(['a', 'b']);
  });

  test('leaves nothing behind', () => {
    queue.drain();
    expect(queue.size).toBe(0);
  });
});

describe('Priorities', () => {
  test('serves urgent items first', () => {
    const queue = createQueue(['slow', '!fast']);
    expect(queue.shift()).toBe('!fast');
  });

  test('keeps insertion order otherwise', () => {
    const queue = createQueue(['one', 'two']);
    expect(queue.shift()).toBe('one');
  });
});

describe('Capacity', () => {
  test('drops the oldest item over the limit', () => {
    const queue = createQueue(['a'], { limit: 1 });
    queue.push('b');
    expect(queue.shift()).toBe('b');
  });

  test('reports the limit', () => {
    expect(createQueue([], { limit: 3 }).limit).toBe(3);
  });
});
