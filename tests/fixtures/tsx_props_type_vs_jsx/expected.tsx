import React from "react";

interface CardProps {
  title: string;
  subtitle?: string;
}

export function Card({ title }: CardProps) {
  return (
    <section className="card">
      <h2 className="card-title">{title}</h2>
    </section>
  );
}
