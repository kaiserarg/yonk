import {
} from '@nestjs/common/utils/shared.utils';
const { SocketModule } = optionalRequire(
);
export class NestApplication
{
  public use(...args: [any, any?]): this {
  }

  private applyFunctionDecoratorIfRegistered(args: [any, any?]): [any, any?] {
    if (!this.appOptions.instrument?.instanceDecorator) {
      return args;
    }
    const [firstArg, secondArg] = args;

    return [
      isFunction(firstArg)
        ? this.appOptions.instrument.instanceDecorator(firstArg)
        : firstArg,
      isFunction(secondArg)
        ? this.appOptions.instrument.instanceDecorator(secondArg)
        : secondArg,
    ];
  }
}
