import { html } from "./html";

export function render(items) {
  const rows = items.map((i) => html(i));
  return rows.join("");
}

export function count(items) {
  return items.length;
}
