import { widgetHelper } from './util.js';

// A base from outside the repo calls its methods by name: never split.
export class Widget extends HTMLElement {
  connectedCallback() {
    return widgetHelper();
  }

  render() {
    return 0;
  }
}
