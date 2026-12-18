export class Clock {
  get(unit) { return this[unit](); }
  hours() { return 24; }
  days() { return 1; }
}
