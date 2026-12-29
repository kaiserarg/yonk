import React from "react";

export function SaveButton({ onSave }: { onSave: () => void }) {
  return <button onClick={onSave} className="primary">Save</button>;
}

export function CancelButton({ onCancel }: { onCancel: () => void }) {
  return <button onClick={onCancel}>Cancel</button>;
}
