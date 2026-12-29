class Counter {
  #count = 0;
  static instances;
  step = 1;

  inc() {
    this.#count += this.step;
  }
}
