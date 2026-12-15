import React from "react";

export function List({ items }) {
  return <ul>{items.map((i) => <li>{i}</li>)}</ul>;
}
