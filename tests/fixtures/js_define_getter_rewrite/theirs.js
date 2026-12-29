var req = exports = module.exports = {};

req.__defineGetter__('protocol', function(){
  var trust = this.app.get('trust proxy fn');
  if (!trust(this.connection.remoteAddress, 0)) {
    return 'http';
  }
  return 'https';
});

req.__defineGetter__('secure', function(){
  return this.protocol == 'https';
});
