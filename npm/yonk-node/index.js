// yonk-node: Yonk's entity-level merge, in-process, from JavaScript.
// See README.md for the API and index.d.ts for the types.
"use strict";

const addon = require("./loader").load();

module.exports = {
  merge: addon.merge,
  parseEntities: addon.parseEntities,
};
