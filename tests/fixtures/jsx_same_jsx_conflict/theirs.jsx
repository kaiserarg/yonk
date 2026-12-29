import React from "react";

export function Greeting({ name }) {
  return (
    <div>
      <p className="greeting">Welcome back, {name}</p>
    </div>
  );
}
