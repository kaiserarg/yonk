export const MAX_UPLOAD_MB = 10;

export function allowed(sizeMb: number): boolean {
  return sizeMb <= MAX_UPLOAD_MB;
}
