/**
 * Module dependencies.
 */


// general config

app.get('/', function(req, res){
  res.render('index.ejs');
});
app.use(function(req, res, next){

});

