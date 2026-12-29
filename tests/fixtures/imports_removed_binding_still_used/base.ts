import { expect } from 'chai';
import * as sinon from 'sinon';
import { Server } from './server';

describe('Server', () => {
  it('starts', () => {
    const spy = sinon.spy();
    new Server().listen(spy);
    expect(spy.called).to.be.true;
  });
});
