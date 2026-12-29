
var describePromises = global.Promise ? describe : describe.skip

var shouldSkipQuery = require('./support/utils').shouldSkipQuery

describe('app.router', function(){
  describe('methods', function(){
    methods.forEach(function(method){
      router.get('/(.*).(.*)', function (req, res) {
      });
      router.get('/(.*)', function (req, res) {
      });
      app.get('/user(s?)/:user/:op', function(req, res){
      });
    })
    app.get('/:path+', function (req, res, next) {
    });
    app.get('/(.*)', function (req, res, next) {
    });
  })
})
