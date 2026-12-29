import React from "react";

export function Greeting({ name }) {
  return (
    <div>
      <p className="greeting">Hello, {name}</p>
    </div>
  );
}
