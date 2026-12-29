import { Retry } from "./retry";

export class Client {
  @Retry(3)
  fetch(url: string): string {
    return url.trim();
  }
}
