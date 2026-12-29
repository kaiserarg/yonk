function sendSmall(req, res) {
  res.send( 'ok' );
}

function sendLargeBody(req, res) {
  var str = Array(1024 *  2).join( '-' );
  res.set('Content-Type','text/plain');
  res.send(str);
}
