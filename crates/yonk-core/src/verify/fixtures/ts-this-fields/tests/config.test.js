import { ConfigInterval } from '../src/config_interval.js';
import { DateTime } from '../src/datetime.js';
import { Duration } from '../src/duration.js';

test('config', () => {
  expect(Duration.fromMillis(0).toHuman()).toBe('0ms');
  expect(new ConfigInterval({ start: new DateTime(1) }).format()).toBe('T1');
});
