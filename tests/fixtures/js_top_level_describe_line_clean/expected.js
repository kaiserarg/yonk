
var express = require('..');
var request = require('supertest');

describe('res', function(){
  describe('.set(field, value)', function(){
    it('should set the header', function(){
      res.set('Content-Type', 'text/x-foo; charset=utf-8');
    })
  })

  describe('.set(object)', function(){
    it('should coerce to a string', function(){
      var app = express();
      app.set({ 'X-Number': 123 });
    })
  })
})
