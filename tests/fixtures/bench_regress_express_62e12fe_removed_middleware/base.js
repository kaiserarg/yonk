exports.a = require('a');

/**
 * Removed names throw.
 */

[
  'b',
  'x',
].forEach(function (name) {
  Object.defineProperty(exports, name, {
    get: function () { throw new Error(name + ' was removed'); }
  });
});
