import React, { useState } from "react";

export function Counter({ start }: { start: number }) {
  const [count, setCount] = useState(start);
  const [step, setStep] = useState(1);

  const increment = () => setCount(count + 1);

  return <button onClick={increment}>{count}</button>;
}
