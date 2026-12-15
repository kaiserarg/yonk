import { html } from "./html";

export class View {
  render(items) {
    const rows = items.map((i) => html(i));
    return rows.join("\n");
  }
}

export function count(items) {
  return items.length;
}
