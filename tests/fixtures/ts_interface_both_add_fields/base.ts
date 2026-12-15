export interface ButtonProps {
  label: string;
  onClick(): void;
}

export function render(props: ButtonProps): string {
  return props.label;
}
