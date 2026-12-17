<script lang="ts">
  import type { ProfileView } from '#src/generated/protocol';

  import UserSupporterBadge from '#lib/supporter/UserSupporterBadge.svelte';
  import { profileSupporterAppearance } from '#lib/supporter/variants.js';

  interface Props {
    userId: string;
    displayName: string;
    profile: ProfileView | null;
    isSelf: boolean;
  }

  let { userId, displayName, profile, isSelf }: Props = $props();
</script>

{#if profile?.supporter_awards}
  <UserSupporterBadge
    {userId}
    awards={profile.supporter_awards}
    name={displayName}
    isOwnBadge={isSelf}
    class="profile-supporter-badge"
    {...profileSupporterAppearance(profile.extra)}
  />
{/if}

<style>
  :global(.profile-supporter-badge) {
    align-self: center;
    margin-inline: auto calc(-1 * var(--space-100));
    order: 1;
  }
</style>
