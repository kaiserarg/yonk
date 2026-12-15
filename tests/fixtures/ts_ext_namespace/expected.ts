export namespace Geometry {
  export function area(w: number, h: number): number {
    return Math.abs(w * h);
  }
  export function perimeter(w: number, h: number): number {
    return 2 * Math.abs(w + h);
  }
}
