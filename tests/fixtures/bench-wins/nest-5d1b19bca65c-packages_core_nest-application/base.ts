import {
} from '@nestjs/common/utils/shared.utils';
const { SocketModule } = optionalRequire(
);
export class NestApplication
{
  public use(...args: [any, any?]): this {
  }
}
