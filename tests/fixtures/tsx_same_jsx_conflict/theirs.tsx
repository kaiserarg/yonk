import React from "react";

export function SaveButton({ onSave }: { onSave: () => void }) {
  return <button onClick={onSave} disabled={false}>Save changes</button>;
}

export function CancelButton({ onCancel }: { onCancel: () => void }) {
  return <button onClick={onCancel}>Cancel</button>;
}
