import { Namespace, Server, ServerOptions, Socket } from 'socket.io';
export class IoAdapter extends AbstractWsAdapter {
  public create(
  ): Server | Namespace {
    return server && namespace && isFunction(server.of)
        ? this.createIOServer(port, opt).of(namespace)
        : this.createIOServer(port, opt);
  }
  public createIOServer(port: number, options?: ServerOptions): Server {
  }
}
