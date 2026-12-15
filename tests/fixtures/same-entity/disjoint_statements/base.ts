export class ValidationPipe {
  constructor(options: ValidationPipeOptions = {}) {
    const { errorHttpStatusCode, exceptionFactory } = options;
    this.errorHttpStatusCode = errorHttpStatusCode || 400;
    this.exceptionFactory =
      options.exceptionFactory || this.createExceptionFactory();
    this.loadValidator();
  }
}
