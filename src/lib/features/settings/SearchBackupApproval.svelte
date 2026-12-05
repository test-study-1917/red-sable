<script lang="ts">
  import { Dialog } from 'bits-ui';
  import type { BackupRequestView } from '#src/generated/protocol';
  import { useCoreClient } from '#lib/core/context.js';
  import { i18n, t } from '#lib/i18n.js';
  import Alert from '#lib/ui/primitives/Alert.svelte';
  import Button from '#lib/ui/primitives/Button.svelte';
  import DialogActions from '#lib/ui/primitives/DialogActions.svelte';
  import DialogFrame from '#lib/ui/primitives/DialogFrame.svelte';

  const core = useCoreClient();
  let requests = $state.raw<BackupRequestView[]>([]);
  let request = $derived(requests[0]);
  let requestId = $derived(request?.request_id);
  let open = $state(false);
  let busy = $state(false);
  let error = $state<string | null>(null);

  $effect(() => {
    requests = [];
    error = null;
    if (!core.session) return;
    let revision = 0;
    let active = true;
    function refresh(): void {
      const nextRevision = ++revision;
      void core.rpc.search_backup.requests({}).then(
        (next) => {
          if (active && nextRevision === revision) requests = next.requests;
        },
        () => {}
      );
    }
    const unsubscribe = core.subscribeEvents((event) => {
      if (event.type === 'search_backup_requests') refresh();
    });
    refresh();
    return () => {
      active = false;
      unsubscribe();
    };
  });

  $effect(() => {
    open = requestId !== undefined;
    error = null;
  });

  async function respond(approved: boolean): Promise<void> {
    if (!request || busy) return;
    const requested = request;
    const account = core.session?.account_id;
    busy = true;
    error = null;
    try {
      await core.rpc.search_backup.respond({ request_id: requested.request_id, approved });
      if (core.session?.account_id === account) {
        requests = requests.filter((item) => item.request_id !== requested.request_id);
      }
    } catch {
      if (core.session?.account_id === account && request?.request_id === requested.request_id) {
        open = true;
        error = t('settings.searchBackupRespondFailed');
      }
    } finally {
      busy = false;
    }
  }
</script>

{#if request}
  {#key request.request_id}
    <DialogFrame
      bind:open
      variant="verification"
      onOpenChange={(open) => {
        if (!open) void respond(false);
      }}
    >
      <div class="backup-approval">
        <Dialog.Title>{i18n.t('settings.searchBackupApprovalTitle')}</Dialog.Title>
        <Dialog.Description>
          {i18n.t('settings.searchBackupApprovalDescription', {
            device: request.device_id,
            backup: request.backup_id,
          })}
        </Dialog.Description>
        {#if error}<Alert variant="critical" role="alert">{error}</Alert>{/if}
        <DialogActions>
          <Button variant="ghost" disabled={busy} onclick={() => void respond(false)}>
            {i18n.t('settings.searchBackupDecline')}
          </Button>
          <Button loading={busy} disabled={busy} onclick={() => void respond(true)}>
            {i18n.t('settings.searchBackupApprove')}
          </Button>
        </DialogActions>
      </div>
    </DialogFrame>
  {/key}
{/if}

<style>
  .backup-approval {
    display: grid;
    gap: var(--space-300);
    overflow-wrap: anywhere;
    width: min(24rem, calc(100vw - 2rem));
  }

  .backup-approval > :global(h2) {
    font-size: var(--font-size-heading);
    margin: 0;
  }

  .backup-approval > :global(p) {
    color: var(--surface-var-on-container);
    font-size: var(--font-size-small);
    margin: 0;
  }
</style>
