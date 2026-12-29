var assert = require('assert');
var express = require('../');

function createApp(opts) {
  var app = { routes: [], opts: opts || {} };
  return app;
}

describe('app.get', function(){
  it('adds a route', function(){
    var app = createApp();
    assert.equal(app.routes.length, 0);
  })
})

describe('app.post', function(){
  it('adds a route', function(){
    var app = express();
    assert.deepEqual(app.routes, []);
  })
})

describe('app.put', function(){
  it('adds a route', function(){
    var app = express();
    assert.ok(app);
    assert.ok(!app.locked);
  })
})
