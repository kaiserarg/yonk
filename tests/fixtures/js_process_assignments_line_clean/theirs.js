'use strict';

function loadConfig(env, defaults) {
  var mode = env.NODE_ENV || defaults.mode;
  return mode;
}

process.title = 'server';
process.env.PORT = process.env.PORT || '3000';
process.env.HOST = process.env.HOST || 'localhost';
process.exitCode = 0;
