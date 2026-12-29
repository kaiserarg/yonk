import {
  SSE_METADATA,
} from '@nestjs/common/constants';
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
      const result = await this.interceptorsConsumer.intercept(
      );
    };
    if (!isEmpty(pipes)) {
      return this.pipesConsumer.apply(
      );
    }
  }
}
