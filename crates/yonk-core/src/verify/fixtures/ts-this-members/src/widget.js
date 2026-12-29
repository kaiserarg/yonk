// A base from outside the repo: never split, so `this.area()` stays a
// plain mention.
export class Widget extends HTMLElement {
  draw() {
    return this.area();
  }
}
