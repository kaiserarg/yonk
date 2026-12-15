'use strict';

var express = require('../');

describe('res', function(){
  describe('.send(body)', function(){
    it('should send a string', function(done){
      var app = express();
      done();
    })

    it('should set length', function(done){
      var app = express();
      done();
    })

    it('should send a buffer', function(done){
      buf();
      done();
    })

    it('should send null', function(done){
      nul();
      done();
    })
  })

  describe('.status(code)', function(){
    it('should set status', function(){
      ok();
    })
  })
})
