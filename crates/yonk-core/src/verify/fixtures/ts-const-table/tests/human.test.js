import Duration from '../src/duration.js';
test('human', () => expect(new Duration().toHuman()).toBe('1 day'));
