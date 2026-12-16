import { BaseWrapper } from './sub_base.js';
import { Duration } from './duration.js';

export class ChildWrapper extends BaseWrapper {
  constructor(ms) {
    super(ms);
    this.s = new Duration(ms);
  }
}
