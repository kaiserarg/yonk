import { Retry } from "./retry";

export class Client {
  @Retry(5)
  fetch(url: string): string {
    return url.trim();
  }
}
