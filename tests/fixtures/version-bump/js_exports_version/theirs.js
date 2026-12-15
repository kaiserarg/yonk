var connect = require('connect');

/**
 * Framework version.
 */

exports.version = '2.4.3';

exports.createServer = function(){
  return connect();
};
