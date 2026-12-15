import { Injectable, Memo, Trace } from "./di";

export class Store {
  @Memo()
  load(key: string): string {
    return key.trim();
  }
}
