import { OpenAPIObject } from '../interfaces/open-api-spec.interface.js';
import { SchemaObject } from '../interfaces/schema-object.interface.js';
import { cloneDeep } from 'lodash';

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
