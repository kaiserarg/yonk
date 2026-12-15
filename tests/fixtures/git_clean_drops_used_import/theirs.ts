import { expect } from 'chai';
import * as sinon from 'sinon';
import { Server } from '../server';
import { Client } from '../client';
import { Queue } from '../queue';

export function testStarts() {
  const spy = sinon.spy();
  new Server().listen(spy);
  expect(spy.called).to.equal(true);
}

export function testEmitsReady() {
  const spy = sinon.spy();
  new Server(new Queue()).on('ready', spy);
  expect(spy.callCount).to.equal(1);
}
