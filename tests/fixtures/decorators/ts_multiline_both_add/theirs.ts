import { Component, Injectable, Input } from "./core";

@Injectable({ providedIn: "root" })
export class CardComponent {
  @Input() title = "";

  render(): string {
    return this.title;
  }
}
