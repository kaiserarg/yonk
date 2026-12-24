import * as vscode from 'vscode';
import { DEFAULT_MERGE_METHOD, DELETE_BRANCH_AFTER_MERGE, POST_DONE, PR_SETTINGS_NAMESPACE } from '../common/settingKeys';
import { MergeArguments, PullRequest } from './views';

export class Panel {
	private _item: PullRequest;

	private method(): string {
		return vscode.workspace.getConfiguration(PR_SETTINGS_NAMESPACE).get(DEFAULT_MERGE_METHOD);
	}

	private async merge(args: MergeArguments): Promise<void> {
		await this._item.merge(args.title);
		if (vscode.workspace.getConfiguration(PR_SETTINGS_NAMESPACE).get(DELETE_BRANCH_AFTER_MERGE)) {
			await this._item.deleteBranch();
		}
	}

	private async checkout(): Promise<void> {
		await this._item.checkout(vscode.workspace.getConfiguration(PR_SETTINGS_NAMESPACE).get(POST_DONE));
	}
}
