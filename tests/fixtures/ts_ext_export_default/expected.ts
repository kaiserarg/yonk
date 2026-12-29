export default function greet(name: string): string {
  return `Hello, ${name}!`;
}
export function farewell(name: string, polite = false): string {
  return (polite ? "Goodbye, " : "Bye, ") + name;
}
