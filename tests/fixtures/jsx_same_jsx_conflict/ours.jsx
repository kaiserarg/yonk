import React from "react";

export function Greeting({ name }) {
  return (
    <div>
      <p className="greeting">Hi, {name}!</p>
    </div>
  );
}
