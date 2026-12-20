import type { CoreClient } from '#lib/core/client.svelte.js';

const CUSTOM_REACTIONS_EVENT = 'moe.sable.call_reactions';

export type CustomReaction = {
  name: string;
  emoji: string;
  url: string;
};

type Content = Record<string, unknown> & { reactions?: unknown };
type Account = Pick<CoreClient, 'rpc' | 'accountRevision'>;

function isCustomReaction(entry: unknown): entry is CustomReaction {
  if (typeof entry !== 'object' || entry === null) return false;
  const { name, emoji, url } = entry as Record<string, unknown>;
  return (
    typeof name === 'string' &&
    typeof emoji === 'string' &&
    emoji.trim() !== '' &&
    typeof url === 'string' &&
    url.startsWith('mxc://')
  );
}

function parseCustomReactions(content: unknown): CustomReaction[] {
  const reactions = (content as Content | null)?.reactions;
  if (!Array.isArray(reactions)) return [];
  const sounds = reactions.filter(isCustomReaction);
  return [...new Map(sounds.map((sound) => [sound.url, sound])).values()];
}

export class CustomReactions {
  #list = $state.raw<CustomReaction[]>([]);
  #revision = $state(-1);
  readonly #core: Account;

  constructor(core: Account) {
    this.#core = core;
  }

  get list(): CustomReaction[] {
    return this.#revision === this.#core.accountRevision ? this.#list : [];
  }

  async load(): Promise<void> {
    const revision = this.#core.accountRevision;
    const content = await this.#core.rpc.account.data({ event_type: CUSTOM_REACTIONS_EVENT });
    if (revision !== this.#core.accountRevision) return;
    this.#revision = revision;
    this.#list = parseCustomReactions(content);
  }

  add(reaction: CustomReaction): Promise<void> {
    return this.#update((reactions) => [...reactions, reaction]);
  }

  remove(url: string): Promise<void> {
    return this.#update((reactions) =>
      reactions.filter((entry) => !isCustomReaction(entry) || entry.url !== url)
    );
  }

  async #update(change: (reactions: unknown[]) => unknown[]): Promise<void> {
    const revision = this.#core.accountRevision;
    const content = ((await this.#core.rpc.account.data({ event_type: CUSTOM_REACTIONS_EVENT })) ??
      {}) as Content;
    if (revision !== this.#core.accountRevision) return;
    const current: unknown[] = Array.isArray(content.reactions) ? content.reactions : [];
    const next = { ...content, reactions: change(current) };
    await this.#core.rpc.account.setData({ event_type: CUSTOM_REACTIONS_EVENT, content: next });
    if (revision !== this.#core.accountRevision) return;
    this.#revision = revision;
    this.#list = parseCustomReactions(next);
  }
}
