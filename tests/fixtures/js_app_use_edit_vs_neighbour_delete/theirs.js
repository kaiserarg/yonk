const app = express();

app.use(logger);
app.use(router);

function start() {
  app.listen(3000);
}
