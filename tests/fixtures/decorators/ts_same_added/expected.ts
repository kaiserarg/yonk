import { Injectable, Memo, Trace } from "./di";

export class Store {
  @Trace()
  @Memo()
  load(key: string): string {
    return key.trim();
  }
}
