import { isObject } from '@nestjs/common/utils/shared.utils';
import { catchError, concatMap, map } from 'rxjs/operators';
import {
} from './sse-stream';
export class RouterResponseController {
  public async transformToResult(resultOrDeferred: any) {
    return new Promise<void>((resolve, reject) => {
      const onClose = () => {
      };
      const subscription = observableResult
        .pipe(
          concatMap(
              new Promise<void>(resolve =>
                stream.writeMessage(message, () => resolve()),
              ),
          ),
          catchError(err => {
            stream.writeMessage({ type: 'error', data }, writeError => {
            });
          }),
        )
        .subscribe({
        });
    });
  }
}
