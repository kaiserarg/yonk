import React from "react";

interface CardProps {
  title: string;
  subtitle?: string;
}

export function Card({ title }: CardProps) {
  return (
    <div className="card">
      <h2>{title}</h2>
    </div>
  );
}
