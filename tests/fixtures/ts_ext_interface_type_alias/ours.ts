export interface User {
  id: string;
  name: string;
  email: string;
}
export type UserId = User["id"];
export interface UserPatch {
  name?: string;
}
export type UserPatchFn = (u: User, p: UserPatch) => User;
