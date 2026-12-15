import { isFunction, isNil } from '@nestjs/common/internal';
import { DISCONNECT_EVENT } from '@nestjs/websockets/internal';
export class IoAdapter extends AbstractWsAdapter {
  public create(
  ): Server {
    return server && isFunction(server.of)
        ? this.createIOServer(port, opt).of(namespace)
        : this.createIOServer(port, opt);
  }
  public createIOServer(port: number, options?: any): any {
  }
}
