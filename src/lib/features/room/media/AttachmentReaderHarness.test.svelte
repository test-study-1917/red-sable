<script lang="ts">
  import { untrack, type ComponentProps } from 'svelte';
  import TooltipProvider from '#lib/ui/primitives/TooltipProvider.svelte';
  import { provideAttachmentReader, type getAttachmentReader } from './attachment-reader';
  import AttachmentReader from './AttachmentReader.svelte';

  let {
    reader,
    ...props
  }: ComponentProps<typeof AttachmentReader> & {
    reader: NonNullable<ReturnType<typeof getAttachmentReader>>;
  } = $props();
  provideAttachmentReader(untrack(() => reader));
</script>

<TooltipProvider>
  <div class="room">
    <AttachmentReader {...props} />
  </div>
</TooltipProvider>

<style>
  .room {
    display: flex;
    height: 22rem;
  }
</style>
