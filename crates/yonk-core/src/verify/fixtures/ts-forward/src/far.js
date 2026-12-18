import { wrap } from './wrap.js';
import { relay } from './relay.js';
import { applied } from './lookup.js';

// Builds the names `relayed` and `applied` look up.
export function far(d, u) {
  relay(d, 'to' + u);
  wrap(d, 'to' + u);
  return applied.call(null, d, 'to' + u);
}
