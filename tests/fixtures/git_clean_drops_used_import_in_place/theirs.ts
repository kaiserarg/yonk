import { expect } from 'chai';
import * as sinon from 'sinon';
import { Server } from '../server';
import { Client } from '../client';

export function testStarts() {
  const spy = sinon.spy();
  new Server().listen(spy);
  expect(spy.called).to.equal(true);
}

export function testStops() {
  const server = new Server();
  const stopped = sinon.spy();
  server.on('stop', stopped);
  server.stop();
  expect(server.running).to.equal(false);
}
