export function login(user: User) {
  return session.start(user);
}

export function refresh(user: User) {
  return session.renew(user);
}
