import {
  ChangeDetectionStrategy,
  Component,
  computed,
  inject,
  input,
  output,
  signal,
} from '@angular/core';
import type { NotRecoverableFile } from '../../../core/models';
import { CurrentRepoService } from '../../../core/services/current-repo.service';
import { messageFromUnknown } from '../../../core/services/git-auth-error';
import { notRecoverableRow } from '../../../core/services/ops/not-recoverable';
import { TauriGitService } from '../../../core/services/tauri-git.service';
import { ToastService } from '../../../core/services/toast.service';
import { YoruBadge, YoruButton, YoruDialog, YoruSectionHeader } from '../../ui';

/** What the user chose in front of a checkout that would lose local work. */
export type CheckoutChoice = 'stash' | 'force' | 'cancel';

/**
 * Shown when `checkout_branch` reports `would_overwrite`: the files it lists
 * are the ones the switch would clobber, so they are the whole decision.
 */
@Component({
  selector: 'app-checkout-dirty-dialog',
  imports: [YoruBadge, YoruButton, YoruDialog, YoruSectionHeader],
  templateUrl: './checkout-dirty-dialog.html',
  changeDetection: ChangeDetectionStrategy.OnPush,
})
export class CheckoutDirtyDialog {
  readonly branch = input.required<string>();
  readonly files = input.required<readonly string[]>();

  readonly chose = output<CheckoutChoice>();

  /** `null` while the preview is in flight. */
  private readonly unrecoverable = signal<readonly NotRecoverableFile[] | null>(null);

  protected readonly loading = computed(() => this.unrecoverable() === null);
  protected readonly rows = computed(() =>
    (this.unrecoverable() ?? []).map(notRecoverableRow),
  );

  constructor() {
    const toast = inject(ToastService);
    const path = inject(CurrentRepoService).repo()?.path;
    if (!path) {
      this.chose.emit('cancel');
      return;
    }
    inject(TauriGitService)
      .previewDiscard(path, { kind: 'tracked_changes' })
      .then(
        (preview) => this.unrecoverable.set(preview.not_recoverable),
        (error: unknown) => {
          toast.error(messageFromUnknown(error));
          this.chose.emit('cancel');
        },
      );
  }
}
