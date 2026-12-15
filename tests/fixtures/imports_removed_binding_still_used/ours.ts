import { Server } from './server';

describe('Server', () => {
  it('starts', () => {
    const spy = vi.fn();
    new Server().listen(spy);
    expect(spy).toHaveBeenCalled();
  });
});
