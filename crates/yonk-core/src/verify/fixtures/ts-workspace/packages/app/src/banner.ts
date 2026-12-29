import { shout } from "@acme/shared";

export function banner(name: string): string {
  return `** ${shout(name)} **`;
}
