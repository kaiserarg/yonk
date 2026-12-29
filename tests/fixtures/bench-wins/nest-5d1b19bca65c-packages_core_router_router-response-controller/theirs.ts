import { SSE_ABORT_CONTROLLER } from '@nestjs/common/decorators/http/sse-signal.decorator';
import { isObject } from '@nestjs/common/utils/shared.utils';
import { catchError, concatMap, map } from 'rxjs/operators';
import {
} from './sse-stream';
export class RouterResponseController {
  public async transformToResult(resultOrDeferred: any) {
    return new Promise<void>((resolve, reject) => {
      const finalize = () => {
      };
      Promise.resolve(result)
        .then(observableResult => {
          subscription = observableResult
            .pipe(
              concatMap(
                  new Promise<void>(resolve =>
                    stream.writeMessage(message, () => resolve()),
                  ),
              ),
            )
            .subscribe({
            });
        });
    });
  }
}
