'use strict';

var http = require('http');
var Router = require('./router');
var setPrototypeOf = require('setprototypeof');
var slice = Array.prototype.slice;

var app = exports = module.exports = {};

app.init = function init() {
  this.cache = {};
  this.settings = {};
};

app.defaultConfiguration = function defaultConfiguration() {
  var parent = this.parent;
  if (parent) {
    setPrototypeOf(this.request, parent.request);
    setPrototypeOf(this.response, parent.response);
  }
};

app.handle = function handle(req, res, callback) {
  var router = new Router();
  router.handle(req, res, callback);
};

app.listen = function listen() {
  var server = http.createServer(this);
  return server.listen.apply(server, slice.call(arguments));
};
