import React, { useState } from "react";

export function SearchBox({ onSearch }) {
  const [query, setQuery] = useState("");
  const inputRef = useRef(null);

  function submit(e) {
    e.preventDefault();
    onSearch(query);
  }

  const results = useMemo(() => query.trim(), [query]);

  return (
    <form onSubmit={submit}>
      <input value={query} onChange={(e) => setQuery(e.target.value)} />
    </form>
  );
}
