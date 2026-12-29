import { expect } from 'chai';
import { Server } from '../server';
import { Client } from '../client';

export function testStarts() {
  const spy = vi.fn();
  new Server().listen(spy);
  expect(spy.called).to.equal(true);
}

export function testStops() {
  const server = new Server();
  server.stop();
  expect(server.running).to.equal(false);
}
