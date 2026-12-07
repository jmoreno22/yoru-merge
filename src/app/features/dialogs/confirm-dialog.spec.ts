// @vitest-environment jsdom
import { provideZonelessChangeDetection } from '@angular/core';
import { type ComponentFixture, TestBed } from '@angular/core/testing';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { provideTestIcons } from '../../../testing/icons';
import {
  installWebAnimations,
  type WebAnimationsStub,
} from '../../../testing/web-animations';
import { ConfirmDialog } from './confirm-dialog';
import { type ConfirmRequest, DialogsService } from './dialogs.service';

describe('ConfirmDialog double confirm', () => {
  let fixture: ComponentFixture<ConfirmDialog>;
  let animations: WebAnimationsStub;

  beforeEach(async () => {
    animations = installWebAnimations();
    TestBed.configureTestingModule({
      providers: [provideZonelessChangeDetection(), ...provideTestIcons()],
    });
    fixture = TestBed.createComponent(ConfirmDialog);
    await fixture.whenStable();
  });

  afterEach(() => animations.restore());

  async function armedText(request: ConfirmRequest): Promise<string> {
    void TestBed.inject(DialogsService).confirm(request);
    await fixture.whenStable();
    const accept = document.querySelector<HTMLElement>(
      '[data-testid="confirm-accept"]',
    );
    accept?.click();
    await fixture.whenStable();
    return (
      document.querySelector('[data-testid="confirm-armed"]')?.textContent?.trim() ?? ''
    );
  }

  it('does not claim an undoable action cannot be undone', async () => {
    const text = await armedText({
      title: 'Reset main',
      body: 'main will point at abc1234.',
      doubleConfirm: true,
    });

    expect(text).toBe('Press again to confirm.');
  });

  it('says so when the action cannot be undone', async () => {
    const text = await armedText({
      title: 'Force push',
      body: 'Force pushing main rewrites the remote branch.',
      doubleConfirm: true,
      irreversible: true,
    });

    expect(text).toBe('Press again to confirm. This cannot be undone.');
  });
});
