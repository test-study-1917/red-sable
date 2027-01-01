<script lang="ts">
  import BackIcon from 'phosphor-svelte/lib/CaretLeftIcon';

  import { i18n } from '#lib/i18n.js';
  import PanelHeaderButton from '#lib/ui/primitives/PanelHeaderButton.svelte';

  interface Props {
    onBack: () => void;
  }

  let { onBack }: Props = $props();
</script>

<PanelHeaderButton class="back-button" label={i18n.t('timeline.back')} onclick={onBack}>
  <BackIcon class="mirror-rtl" />
</PanelHeaderButton>
