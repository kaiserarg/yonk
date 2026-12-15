res.clearCookie = function clearCookie(name, options) {
  const opts = { path: '/', ...options, expires: new Date(1) };
  return this.cookie(name, '', opts);
};
