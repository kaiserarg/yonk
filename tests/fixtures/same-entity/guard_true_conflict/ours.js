res.clearCookie = function clearCookie(name, options) {
  var opts = merge({ path: '/' }, options, { expires: new Date(1) });
  return this.cookie(name, '', opts);
};
