exports.a = require('a');
exports.b = require('b');

/**
 * Removed names throw.
 */

;[
  'x',
].forEach(function (name) {
  Object.defineProperty(exports, name, {
    get: function () { throw new Error(name + ' was removed'); }
  });
});
