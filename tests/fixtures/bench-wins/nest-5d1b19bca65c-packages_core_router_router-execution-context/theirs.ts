import {
  SSE_METADATA,
} from '@nestjs/common/constants';
import { SSE_ABORT_CONTROLLER } from '@nestjs/common/decorators/http/sse-signal.decorator';
import { Observable } from 'rxjs';
import {
} from '../guards';
import {
} from '../helpers/handler-metadata-storage';
import {
} from './router-response-controller';
export class RouterExecutionContext {
  constructor(
  ) {
    const {
    } = this.getMetadata(
    );
      <TRequest, TResponse>(
    ) => {
      const resultOrDeferred = this.interceptorsConsumer.intercept(
      );
    };
    if (!isEmpty(pipes)) {
      return this.pipesConsumer.apply(
      );
    }
  }
}
