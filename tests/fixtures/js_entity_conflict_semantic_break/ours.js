function helper() {
  return 1;
}

describe(suite, function(){
  it('a', function(){
    helper();
  })

  it('b', function(){
    other();
  })

  it('c', function(){
    helper();
  })
})
