import type {
  SSE_METADATA,
} from '@nestjs/common/internal';
import type { StandardSchemaV1 } from '@standard-schema/spec';
import { Observable } from 'rxjs';
import {
} from '../guards/index.js';
import {
} from '../helpers/handler-metadata-storage.js';
import {
} from './router-response-controller.js';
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
    if (!isEmptyArray(pipes)) {
    }
  }
}
