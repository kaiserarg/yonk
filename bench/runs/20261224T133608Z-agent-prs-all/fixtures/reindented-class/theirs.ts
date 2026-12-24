import { z } from "zod";

export class RejectedAuditActionService {
    readonly VERSION = 1;
    private helper: AuditActionServiceHelper;

    constructor() {
        this.helper = new AuditActionServiceHelper({
            latestVersion: this.VERSION,
        });
    }

    getVersionedData(fields: unknown) {
        return this.helper.getVersionedData(fields);
    }

    getDisplayJson({ storedData }: GetDisplayJsonParams): DisplayData {
        const { fields } = this.helper.parseStored({ version: storedData.version, fields: storedData.fields });
        return {
            rejectionReason: fields.rejectionReason,
        };
    }
}
