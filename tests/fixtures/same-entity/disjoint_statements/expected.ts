export class ValidationPipe {
  constructor(options: ValidationPipeOptions = {}) {
    const { errorHttpStatusCode, exceptionFactory } = options;
    this.errorHttpStatusCode = errorHttpStatusCode || 400;
    this.errorFormat = options.errorFormat || 'list';
    this.exceptionFactory = exceptionFactory || this.createExceptionFactory();
    this.loadValidator();
  }
}
