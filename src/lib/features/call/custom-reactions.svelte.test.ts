import { expect, test, vi } from 'vitest';
import { createRpc, type RpcCall } from '#src/generated/protocol';
import { CustomReactions } from './custom-reactions.svelte';

test('custom sounds preserve other account data and cannot follow a switched account', async () => {
  const sound = { name: 'horn', emoji: '📯', url: 'mxc://example.org/horn' };
  const other = { name: 'legacy', emoji: '🎷', url: 'https://example.org/clip' };
  const content = { extra: 1, reactions: [other] };
  const call = vi.fn<RpcCall>((method) =>
    Promise.resolve(method === 'account.data' ? content : null)
  );
  const core = { rpc: createRpc(call), accountRevision: 1 };
  const custom = new CustomReactions(core);
  await custom.add(sound);
  expect(call).toHaveBeenLastCalledWith('account.set_data', {
    event_type: 'moe.sable.call_reactions',
    content: { extra: 1, reactions: [other, sound] },
  });
  expect(custom.list).toEqual([sound]);
  call.mockClear();
  const pending = custom.remove(sound.url);
  core.accountRevision++;
  await pending;
  expect(custom.list).toEqual([]);
  expect(call).toHaveBeenCalledOnce();
});
