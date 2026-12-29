import React from "react";

export function Avatar({ url }: { url: string }) {
  return <img src={url} />;
}

export function Badge({ label }: { label: string }) {
  return <span className="badge">{label}</span>;
}
