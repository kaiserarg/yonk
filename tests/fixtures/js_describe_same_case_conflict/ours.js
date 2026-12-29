'use strict';

var express = require('../');

describe('res', function(){
  describe('.send(body)', function(){
    it('should send a string', function(done){
      var app = express();
      app.send('a');
      done();
    })

    it('should set length', function(done){
      var app = express();
      done();
    })
  })

  describe('.status(code)', function(){
    it('should set status', function(){
      ok();
    })
  })
})
