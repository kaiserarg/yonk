'use strict';

function configure(env) {
  return env.NODE_ENV || 'development';
}

process.title = 'server';
process.env.PORT = process.env.PORT || '8080';
process.env.HOST = process.env.HOST || 'localhost';
process.exitCode = 0;
process.on('exit', function(){});
