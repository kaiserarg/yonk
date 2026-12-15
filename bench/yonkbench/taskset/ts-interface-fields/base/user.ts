export interface User {
  id: number;
  name: string;
}

export function display(u: User): string {
  return `${u.name} (#${u.id})`;
}
