import React from "react";

export function EmptyState() {
  return <p>Nothing here yet.</p>;
}

export function List({ items }) {
  return <ul className="list">{items.map((i) => <li key={i}>{i}</li>)}</ul>;
}
