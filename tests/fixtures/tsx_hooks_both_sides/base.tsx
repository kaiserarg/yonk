import React, { useState } from "react";

export function Counter({ start }: { start: number }) {
  const [count, setCount] = useState(start);

  const increment = () => setCount(count + 1);

  return <button onClick={increment}>{count}</button>;
}
