/**
 * Module dependencies.
 */


// general config


app.use(function(req, res, next){
});

app.get('/', function(req, res){
  res.render('index.ejs');
});
