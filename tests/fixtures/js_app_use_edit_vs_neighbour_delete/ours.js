const app = express();

function legacy(req, res) {
  res.send('old');
}
app.use(logger);
app.use(router, { strict: true });

function start() {
  app.listen(3000);
}
