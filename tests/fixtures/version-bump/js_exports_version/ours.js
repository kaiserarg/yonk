var connect = require('connect');

/**
 * Framework version.
 */

exports.version = '2.5.0';

exports.createServer = function(){
  return connect();
};
