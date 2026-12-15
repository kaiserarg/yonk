function assist(n) {
  const factor = compute(n);
  return factor * 2;
}

describe(suite, function(){
  it('a', function(){
    assist();
  })

  it('b', function(){
    other();
  })
})
