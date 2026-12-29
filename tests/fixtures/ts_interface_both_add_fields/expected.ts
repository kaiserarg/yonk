export interface ButtonProps {
  label: string;
  onClick(): void;
  disabled?: boolean;
  /** Visual style. */
  variant: "primary" | "secondary";
}

export function render(props: ButtonProps): string {
  return props.label;
}
