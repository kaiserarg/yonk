import { Injectable, Memo, Trace } from "./di";

export class Store {
  load(key: string): string {
    return key.trim();
  }
}
