import { MergeResult, ReadyReply, ReviewType } from "./views";

export const kinds = [ReviewType.Comment, MergeResult.Clean];

export function ready(): ReadyReply {
  return { ready: true };
}
