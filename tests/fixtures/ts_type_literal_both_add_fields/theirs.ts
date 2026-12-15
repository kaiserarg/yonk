export type UserDto = {
  id: string;
  name: string;
  [extra: string]: unknown;
};

export const empty: UserDto = { id: "", name: "" };
