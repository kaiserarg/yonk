var req = exports = module.exports = {};

defineGetter(req, 'protocol', function protocol(){
  var trust = this.app.get('trust proxy fn');
  if (!trust(this.connection.remoteAddress, 0)) {
    return 'http';
  }
  return 'https';
});

defineGetter(req, 'secure', function secure(){
  return this.protocol == 'https';
});

function defineGetter(obj, name, getter) {
  Object.defineProperty(obj, name, { configurable: true, enumerable: true, get: getter });
}
