export function login(user: User) {
  return session.start(user);
}
