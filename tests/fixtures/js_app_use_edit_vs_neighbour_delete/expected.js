const app = express();

app.use(logger);
app.use(router, { strict: true });

function start() {
  app.listen(3000);
}
