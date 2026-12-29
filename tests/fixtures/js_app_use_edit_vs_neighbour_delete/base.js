const app = express();

function legacy(req, res) {
  res.send('old');
}
app.use(logger);
app.use(router);

function start() {
  app.listen(3000);
}
