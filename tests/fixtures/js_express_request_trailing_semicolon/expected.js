'use strict';

var req = exports = module.exports = {};

exports.get = function(name){
  return this.headers[name.toLowerCase()];
};

exports.accepts = function(){
  return true;
};

function isFresh(req) {
  return req.fresh;
}

/**
 * Helper function for creating a getter on an object.
 */
function defineGetter(obj, name, getter) {
  Object.defineProperty(obj, name, {
    get: getter
  });
};
