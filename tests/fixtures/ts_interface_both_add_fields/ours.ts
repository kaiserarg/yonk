export interface ButtonProps {
  label: string;
  onClick(): void;
  disabled?: boolean;
}

export function render(props: ButtonProps): string {
  return props.label;
}
