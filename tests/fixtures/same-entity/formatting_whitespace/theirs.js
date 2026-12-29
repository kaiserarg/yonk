function sendLargeBody(req, res) {
  var str = Array(1024 *  2).join( '-' );
  res.send(str);
}
