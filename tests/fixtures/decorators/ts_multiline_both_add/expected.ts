import { Component, Injectable, Input } from "./core";

@Component({
  selector: "app-card",
  template: `<div class="card">
    {{ title }}
  </div>`,
})
@Injectable({ providedIn: "root" })
export class CardComponent {
  @Input() title = "";

  render(): string {
    return this.title;
  }
}
