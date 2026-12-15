import React from "react";

export function Nav({ links }) {
  return (
    <nav>
      {links.map((l) => (
        <a href={l.href}>{l.label}</a>
      ))}
    </nav>
  );
}

export function Sidebar({ items }) {
  return (
    <aside>
      {items.map((i) => (
        <p key={i}>{i}</p>
      ))}
    </aside>
  );
}
