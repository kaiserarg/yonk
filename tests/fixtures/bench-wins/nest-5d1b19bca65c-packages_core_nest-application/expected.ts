import {
} from '@nestjs/common/internal';
export class NestApplication
{
  public use(...args: [any, any?]): this {
  }

  private async loadSocketModule() {
    if (!this.socketModule) {
      const socketModule = await optionalRequire(
        '@nestjs/websockets/socket-module',
        () => import('@nestjs/websockets/socket-module.js'),
      );
      if (socketModule?.SocketModule) {
        this.socketModule = new socketModule.SocketModule();
      }
    }
  }

  private async loadMicroservicesModule() {
    if (!this.microservicesModule) {
      const msModule = await optionalRequire(
        '@nestjs/microservices/microservices-module',
        () => import('@nestjs/microservices/microservices-module.js'),
      );
      if (msModule?.MicroservicesModule) {
        this.microservicesModule = new msModule.MicroservicesModule();
        // Pre-cache the main barrel so connectMicroservice() can stay synchronous
        await loadPackage(
          '@nestjs/microservices',
          'NestFactory',
          () => import('@nestjs/microservices'),
        );
      }
    }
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
