export function login(user: User) {
  return session.start(user);
}

export function logout(user: User) {
  session.end(user);
}

export function refresh(user: User) {
  return session.renew(user);
}
