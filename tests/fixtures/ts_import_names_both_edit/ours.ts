import { ReadyReply, ReviewType, SubmitReply } from "./views";

export const kinds = [ReviewType.Comment];

export function ready(): ReadyReply {
  return { ready: true };
}
