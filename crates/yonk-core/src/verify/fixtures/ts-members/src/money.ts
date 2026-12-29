import { pad, plainHelper } from './util.js';

export abstract class Base {
  abstract kind(): string;

  describe(): string {
    return this.kind() + pad(1);
  }
}

export class Money extends Base {
  private cents: number;
  #rounding = 2;

  constructor(cents: number) {
    super();
    this.cents = cents;
  }

  kind(): string {
    return 'money';
  }

  add(other: Money): Money {
    return new Money(this.cents + other.cents);
  }

  scale(n: number): Money;
  scale(n: string): Money;
  scale(n: number | string): Money {
    return new Money(this.cents * Number(n) * plainHelper());
  }
}
