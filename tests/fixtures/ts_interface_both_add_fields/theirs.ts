export interface ButtonProps {
  label: string;
  onClick(): void;
  /** Visual style. */
  variant: "primary" | "secondary";
}

export function render(props: ButtonProps): string {
  return props.label;
}
