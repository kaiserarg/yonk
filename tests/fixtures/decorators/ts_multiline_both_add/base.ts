import { Component, Injectable, Input } from "./core";

export class CardComponent {
  @Input() title = "";

  render(): string {
    return this.title;
  }
}
