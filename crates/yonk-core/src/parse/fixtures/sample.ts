// Copyright header, not attached to anything.

import { a } from "./a";
import type { B } from "./b";

import * as c from "c";

/** The answer. */
export const ANSWER = 42;

export const add = (x: number, y: number): number => x + y;

export interface Shape {
  area(): number;
}

type Id = string;

export enum Color {
  Red,
  Green,
}

export function overload(x: string): string;
export function overload(x: number): number;
export function overload(x: unknown): unknown {
  return x;
}

@sealed
export class Circle implements Shape {
  radius = 1;

  constructor(radius: number) {
    this.radius = radius;
  }

  /** Area of the circle. */
  area(): number {
    return Math.PI * this.radius ** 2;
  }

  get diameter(): number {
    return this.radius * 2;
  }

  set diameter(d: number) {
    this.radius = d / 2;
  }

  @memo
  static unit(): Circle {
    return new Circle(1);
  }
}

namespace Geometry {
  export const ORIGIN = 0;
}

console.log(add(1, 2));

export default function main() {}
