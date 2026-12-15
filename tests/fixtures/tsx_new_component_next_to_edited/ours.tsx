import React from "react";

export function Avatar({ url }: { url: string }) {
  return <img src={url} alt="avatar" />;
}
