export type UserDto = {
  id: string;
  name: string;
  email: string;
  [extra: string]: unknown;
};

export const empty: UserDto = { id: "", name: "" };
