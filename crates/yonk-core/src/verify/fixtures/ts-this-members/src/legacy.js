// Its prototype is touched: a method may run with another `this`.
export class Legacy {
  run() {
    return this.area();
  }

  stop() {
    return 0;
  }
}

Legacy.prototype.extra = 1;
