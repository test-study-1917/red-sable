<script lang="ts">
  import { onDestroy } from 'svelte';

  import type { InspectOk } from '#src/generated/protocol';
  import { isCoreError } from '#src/transport';
  import { useCoreClient } from '#lib/core/context.js';
  import { i18n, t } from '#lib/i18n.js';
  import { copyText } from '#lib/platform/clipboard.js';
  import { pickFiles } from '#lib/platform/files.js';
  import {
    readSearchBackupHeader,
    restoreSearchBackup,
    saveSearchBackup,
  } from '#lib/search/search-backup.js';
  import Alert from '#lib/ui/primitives/Alert.svelte';
  import Button from '#lib/ui/primitives/Button.svelte';
  import Label from '#lib/ui/primitives/Label.svelte';
  import SettingsRow from '#lib/ui/primitives/SettingsRow.svelte';
  import TextInput from '#lib/ui/primitives/TextInput.svelte';
  import '#lib/ui/primitives/settings-row.css';

  const core = useCoreClient();
  let fileInput = $state<HTMLInputElement>();
  let selected = $state.raw<{ file: File; header: string; backup: InspectOk } | null>(null);
  let exportKey = $state<string | null>(null);
  let recoveryKey = $state('');
  let busy = $state<
    'export' | 'pick' | 'restore-key' | 'restore-approved' | 'request' | 'verify' | null
  >(null);
  let approval = $state<'waiting' | 'approved' | 'declined' | 'unverified' | null>(null);
  let error = $state<string | null>(null);
  let notice = $state<string | null>(null);

  const lifetime = new AbortController();
  let approvalTimer: ReturnType<typeof setTimeout> | undefined;
  onDestroy(() => {
    lifetime.abort();
    clearTimeout(approvalTimer);
  });

  $effect(() => {
    if (!core.session) return;
    return core.subscribeEvents((event) => {
      if (
        event.type !== 'search_backup_response' ||
        event.backup_id !== selected?.backup.backup_id
      ) {
        return;
      }
      if (!event.approved) clearTimeout(approvalTimer);
      approval = event.approved ? 'approved' : 'declined';
    });
  });

  function messageFor(cause: unknown, fallback: string): string {
    if (isCoreError(cause, 'search_backup_wrong_account'))
      return t('settings.searchBackupWrongAccount');
    if (isCoreError(cause, 'invalid_backup')) return t('settings.searchBackupInvalid');
    if (isCoreError(cause, 'search_backup_unverified')) return t('settings.searchBackupUnverified');
    return t(fallback);
  }

  async function exportBackup(): Promise<void> {
    busy = 'export';
    error = null;
    notice = null;
    try {
      exportKey = await saveSearchBackup(core.rpc.search_backup, lifetime.signal);
    } catch (cause) {
      if (!lifetime.signal.aborted) error = messageFor(cause, 'settings.searchBackupSaveFailed');
    } finally {
      busy = null;
    }
  }

  async function copyKey(): Promise<void> {
    if (!exportKey) return;
    error = null;
    try {
      await copyText(exportKey);
      notice = t('common.copied');
    } catch {
      error = t('settings.searchBackupCopyFailed');
    }
  }

  function clearSelection(): void {
    clearTimeout(approvalTimer);
    selected = null;
    recoveryKey = '';
    approval = null;
  }

  async function selectFile(file: File | undefined): Promise<void> {
    if (!file) return;
    busy = 'pick';
    clearSelection();
    error = null;
    notice = null;
    try {
      const header = await readSearchBackupHeader(file);
      const backup = await core.rpc.search_backup.inspect({ header });
      selected = { file, header, backup };
    } catch (cause) {
      error = messageFor(cause, 'settings.searchBackupReadFailed');
    } finally {
      busy = null;
    }
  }

  async function pickBackup(): Promise<void> {
    const picked = await pickFiles('*/*', () => {
      error = t('settings.searchBackupReadFailed');
    });
    if (picked === null) {
      fileInput?.click();
      return;
    }
    await selectFile(picked[0]);
  }

  async function restore(key: string | null): Promise<void> {
    if (!selected || busy) return;
    busy = key === null ? 'restore-approved' : 'restore-key';
    error = null;
    notice = null;
    try {
      await restoreSearchBackup(
        core.rpc.search_backup,
        selected.file,
        selected.header,
        key,
        lifetime.signal
      );
      clearSelection();
      notice = t('settings.searchBackupRestored');
    } catch (cause) {
      if (key === null) approval = null;
      if (!lifetime.signal.aborted) error = messageFor(cause, 'settings.searchBackupRestoreFailed');
    } finally {
      busy = null;
    }
  }

  async function requestApproval(): Promise<void> {
    if (!selected) return;
    busy = 'request';
    error = null;
    clearTimeout(approvalTimer);
    approval = 'waiting';
    approvalTimer = setTimeout(
      () => {
        if (approval === 'waiting' || approval === 'approved') approval = null;
      },
      10 * 60 * 1000
    );
    try {
      await core.rpc.search_backup.request({ header: selected.header });
    } catch (cause) {
      clearTimeout(approvalTimer);
      approval = isCoreError(cause, 'search_backup_unverified') ? 'unverified' : null;
      error = messageFor(cause, 'settings.searchBackupRequestFailed');
    } finally {
      busy = null;
    }
  }

  async function verifySource(): Promise<void> {
    if (!selected || !core.session) return;
    busy = 'verify';
    error = null;
    try {
      await core.requestVerification(core.session.user_id, selected.backup.source_device_id);
    } catch {
      error = t('settings.verificationUnavailable');
    } finally {
      busy = null;
    }
  }
</script>

<ul class="settings-rows">
  <SettingsRow
    id="search-backup-export"
    title={i18n.t('settings.searchBackupExport')}
    description={i18n.t('settings.searchBackupExportHint')}
  >
    <Button
      size="small"
      variant="secondary"
      loading={busy === 'export'}
      disabled={busy !== null || exportKey !== null}
      onclick={() => void exportBackup()}
    >
      {i18n.t('settings.searchBackupSave')}
    </Button>
  </SettingsRow>
</ul>

{#if exportKey}
  <div class="settings-form backup-form">
    <Label for="search-backup-recovery">{i18n.t('settings.searchBackupKey')}</Label>
    <TextInput id="search-backup-recovery" value={exportKey} readonly />
    <p class="settings-note">{i18n.t('settings.searchBackupKeepKey')}</p>
    <div class="backup-actions">
      <Button size="small" variant="secondary" onclick={() => void copyKey()}
        >{i18n.t('settings.searchBackupCopyKey')}</Button
      >
      <Button size="small" variant="ghost" onclick={() => (exportKey = null)}
        >{i18n.t('common.close')}</Button
      >
    </div>
  </div>
{/if}

<ul class="settings-rows">
  <SettingsRow
    id="search-backup-import"
    title={i18n.t('settings.searchBackupRestore')}
    description={i18n.t('settings.searchBackupRestoreHint')}
  >
    <Button
      size="small"
      variant="secondary"
      loading={busy === 'pick'}
      disabled={busy !== null}
      onclick={() => void pickBackup()}
    >
      {i18n.t('settings.searchBackupChooseFile')}
    </Button>
    <input
      bind:this={fileInput}
      type="file"
      accept=".sable-search-backup"
      hidden
      onchange={(event) => {
        void selectFile(event.currentTarget.files?.[0]);
        event.currentTarget.value = '';
      }}
    />
  </SettingsRow>
</ul>

{#if selected}
  <form
    class="settings-form backup-form"
    onsubmit={(event) => {
      event.preventDefault();
      if (recoveryKey.trim()) void restore(recoveryKey.trim());
    }}
  >
    <p class="settings-note backup-file">{selected.file.name}</p>
    <Label for="search-backup-enter-key">{i18n.t('settings.searchBackupKey')}</Label>
    <TextInput
      id="search-backup-enter-key"
      type="password"
      autocomplete="off"
      bind:value={recoveryKey}
      readonly={busy !== null}
    />
    <div class="backup-actions">
      <Button
        type="submit"
        size="small"
        loading={busy === 'restore-key'}
        disabled={busy !== null || !recoveryKey.trim()}
      >
        {i18n.t('settings.searchBackupRestoreAction')}
      </Button>
      <Button size="small" variant="ghost" disabled={busy !== null} onclick={clearSelection}
        >{i18n.t('common.cancel')}</Button
      >
    </div>
    {#if approval === 'approved'}
      <p class="settings-note" role="status">{i18n.t('settings.searchBackupApproved')}</p>
      <div class="backup-actions">
        <Button
          size="small"
          variant="secondary"
          loading={busy === 'restore-approved'}
          disabled={busy !== null}
          onclick={() => void restore(null)}
        >
          {i18n.t('settings.searchBackupRestoreApproved')}
        </Button>
      </div>
    {:else}
      {#if approval === 'waiting'}
        <p class="settings-note" role="status">
          {i18n.t('settings.searchBackupWaiting', { device: selected.backup.source_device_id })}
        </p>
      {:else if approval === 'declined'}
        <p class="settings-note" role="status">{i18n.t('settings.searchBackupDeclined')}</p>
      {/if}
      <div class="backup-actions">
        <Button
          size="small"
          variant="secondary"
          disabled={busy !== null}
          onclick={() => void requestApproval()}
        >
          {i18n.t(
            approval === 'waiting'
              ? 'settings.searchBackupRequestAgain'
              : 'settings.searchBackupRequest'
          )}
        </Button>
        {#if approval === 'unverified'}
          <Button
            size="small"
            variant="secondary"
            disabled={busy !== null}
            onclick={() => void verifySource()}>{i18n.t('settings.verifyDevice')}</Button
          >
        {/if}
      </div>
    {/if}
  </form>
{/if}

{#if error || notice}
  <div class="settings-form">
    {#if error}<Alert variant="critical" role="alert">{error}</Alert>{/if}
    {#if notice}<Alert variant="success" role="status">{notice}</Alert>{/if}
  </div>
{/if}

<style>
  .backup-form {
    background: var(--surface-container);
    border-top: var(--border-width) solid var(--bg-container-line);
    color: var(--surface-on-container);
    gap: var(--space-200);
  }

  .backup-file {
    overflow-wrap: anywhere;
  }

  .backup-actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-200);
  }
</style>
