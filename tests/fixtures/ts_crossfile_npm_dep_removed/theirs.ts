import { cloneDeep } from 'lodash';
import { OpenAPIObject } from '../interfaces/open-api-spec.interface';
import { SchemaObject } from '../interfaces/schema-object.interface';

export class MimetypeContentWrapper {
  public wrap(
    mimetype: string[],
    schema: SchemaObject,
  ): Partial<OpenAPIObject> {
    return {
      content: Object.fromEntries(
        mimetype.map((item) => [item, { schema: cloneDeep(schema) }]),
      ),
    };
  }
}
