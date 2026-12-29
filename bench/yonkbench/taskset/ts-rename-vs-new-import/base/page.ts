import { slug } from "./slug.ts";

export function pageUrl(title: string): string {
  return "/p/" + slug(title);
}
