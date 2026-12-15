'use strict';

var http = require('http');
var Router = require('router');
var setPrototyeOf = require('setprototypeof');
var slice = Array.prototype.slice;

var app = exports = module.exports = {};

app.init = function init() {
  this.cache = {};
  this.settings = {};
};

app.defaultConfiguration = function defaultConfiguration() {
  var parent = this.parent;
  if (parent) {
    setPrototyeOf(this.request, parent.request);
    setPrototyeOf(this.response, parent.response);
  }
};

app.handle = function handle(req, res, callback) {
  setPrototyeOf(req, this.request);
  setPrototyeOf(res, this.response);
  var router = new Router();
  router.handle(req, res, callback);
};

app.listen = function listen() {
  var server = http.createServer(this);
  return server.listen.apply(server, slice.call(arguments));
};
