import Duration from '../src/duration.js';
test('get', () => expect(new Duration().get('h')).toBe(2));
