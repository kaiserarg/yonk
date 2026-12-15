import React from "react";

export function List({ items }) {
  return <ul className="list">{items.map((i) => <li key={i}>{i}</li>)}</ul>;
}
