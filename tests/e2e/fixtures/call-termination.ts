import { mount } from 'svelte';
import '../../../src/styles.css';
import CallTerminationHarness from './call-termination.svelte';

const query = new URLSearchParams(location.search);
if (query.has('dual')) {
  const { loadModel } = await import('#lib/model/model.js');
  await loadModel();
}

const target = document.getElementById('app');
if (!target) throw new Error('Missing fixture mount point');
mount(CallTerminationHarness, {
  target,
  props: {
    dual: query.has('dual'),
    voice: query.has('voice'),
    share: query.has('share'),
    nativeVideo: query.has('native-video'),
  },
});
