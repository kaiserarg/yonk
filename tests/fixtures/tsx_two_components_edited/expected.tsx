import React from "react";

export function Header({ title }: { title: string }) {
  return (
    <h1 className="header" data-testid="header">
      {title}
    </h1>
  );
}

export function Footer({ year }: { year: number }) {
  return <footer className="footer">(c) {year} Acme</footer>;
}
