import {
  ChangeDetectionStrategy,
  Component,
  computed,
  effect,
  inject,
  input,
  output,
  signal,
  untracked,
} from '@angular/core';
import type { NotRecoverableFile } from '../../core/models';
import { CurrentRepoService } from '../../core/services/current-repo.service';
import { messageFromUnknown } from '../../core/services/git-auth-error';
import { notRecoverableRow } from '../../core/services/ops/not-recoverable';
import { TauriGitService } from '../../core/services/tauri-git.service';
import { ToastService } from '../../core/services/toast.service';
import { YoruBadge, YoruButton, YoruDialog, YoruSectionHeader } from '../../shared/ui';
import { discardSummary } from './discard';

/**
 * Confirmation for `discardChanges`. The panel owns the open state and the
 * list of paths; this component turns them into honest copy and asks the
 * backend which of those files a saved discard could not bring back.
 */
@Component({
  selector: 'app-discard-confirm-modal',
  imports: [YoruBadge, YoruButton, YoruDialog, YoruSectionHeader],
  templateUrl: './discard-confirm-modal.html',
  changeDetection: ChangeDetectionStrategy.OnPush,
})
export class DiscardConfirmModal {
  private readonly repo = inject(CurrentRepoService);
  private readonly git = inject(TauriGitService);
  private readonly toast = inject(ToastService);

  readonly open = input<boolean>(false);
  readonly files = input.required<readonly string[]>();
  /** Which of `files` are untracked — those get deleted, not reverted. */
  readonly untracked = input<ReadonlySet<string>>(new Set<string>());

  readonly cancel = output<void>();
  readonly confirm = output<void>();

  /** `null` while the preview is in flight. */
  private readonly unrecoverable = signal<readonly NotRecoverableFile[] | null>(null);

  protected readonly loading = computed(() => this.unrecoverable() === null);
  protected readonly rows = computed(() =>
    (this.unrecoverable() ?? []).map(notRecoverableRow),
  );
  protected readonly summary = computed(() =>
    discardSummary(this.files(), this.untracked()),
  );

  constructor() {
    effect((onCleanup) => {
      if (!this.open()) return;
      const files = [...this.files()];
      const path = untracked(() => this.repo.repo()?.path);
      if (!path) return;

      let stale = false;
      onCleanup(() => {
        stale = true;
      });
      this.unrecoverable.set(null);
      this.git.previewDiscard(path, { kind: 'files', files }).then(
        (preview) => {
          if (!stale) this.unrecoverable.set(preview.not_recoverable);
        },
        (error: unknown) => {
          if (stale) return;
          this.toast.error(messageFromUnknown(error));
          this.cancel.emit();
        },
      );
    });
  }

  protected isUntracked(path: string): boolean {
    return this.untracked().has(path);
  }
}
