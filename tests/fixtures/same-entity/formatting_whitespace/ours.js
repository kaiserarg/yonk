function sendLargeBody(req, res) {
  var str = Array(1000).join('-');
  res.send(str);
}
