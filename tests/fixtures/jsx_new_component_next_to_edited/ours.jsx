import React from "react";

export function EmptyState() {
  return <p>Nothing here yet.</p>;
}

export function List({ items }) {
  return <ul>{items.map((i) => <li>{i}</li>)}</ul>;
}
