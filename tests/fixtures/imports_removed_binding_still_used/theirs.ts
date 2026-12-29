import { expect } from 'chai';
import { EventEmitter } from 'events';
import * as sinon from 'sinon';
import { Server } from './server';

describe('Server', () => {
  it('starts', () => {
    const spy = sinon.spy();
    new Server().listen(spy);
    expect(spy.called).to.be.true;
  });

  it('emits ready', () => {
    const spy = sinon.spy();
    new Server(new EventEmitter()).on('ready', spy);
    expect(spy.calledOnce).to.be.true;
  });
});
