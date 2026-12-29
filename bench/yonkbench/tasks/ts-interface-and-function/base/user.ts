export interface User {
  id: number;
  name: string;
}

export function display(u: User): string {
  return `${u.id}: ${u.name}`;
}

export function byId(us: User[], id: number): User | undefined {
  return us.find((u) => u.id === id);
}
