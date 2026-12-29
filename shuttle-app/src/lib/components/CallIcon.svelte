<script lang="ts" module>
  export type CallIconName =
    | 'phone' | 'hangup' | 'mic' | 'mic-off'
    | 'video' | 'video-off' | 'video-add' | 'video-cancel'
    | 'screen-share' | 'screen-stop'
    | 'landscape' | 'portrait'
    | 'fullscreen' | 'fullscreen-exit' | 'detach' | 'dock'
    | 'minus' | 'plus' | 'check' | 'close';
</script>

<script lang="ts">
  /** Icons of the call controls. Decorative: the button around one carries its name. */
  let { name, size = 20 }: { name: CallIconName; size?: number } = $props();
</script>

{#snippet handset()}
  <path d="M22 16.92v3a2 2 0 0 1-2.18 2 19.79 19.79 0 0 1-8.63-3.07 19.5 19.5 0 0 1-6-6A19.79 19.79 0 0 1 2.12 4.18 2 2 0 0 1 4.11 2h3a2 2 0 0 1 2 1.72c.13.96.36 1.9.7 2.81a2 2 0 0 1-.45 2.11L8.09 9.91a16 16 0 0 0 6 6l1.27-1.27a2 2 0 0 1 2.11-.45c.9.34 1.85.57 2.81.7A2 2 0 0 1 22 16.92z" />
{/snippet}
{#snippet mic()}
  <rect x="9" y="2" width="6" height="12" rx="3" /><path d="M5 11a7 7 0 0 0 14 0M12 18v4" />
{/snippet}
{#snippet camera()}
  <rect x="2" y="6" width="13" height="12" rx="2" /><path d="m15 12 6-3.5v7z" />
{/snippet}
{#snippet monitor()}
  <rect x="2" y="3" width="20" height="14" rx="2" /><path d="M8 21h8M12 17v4" />
{/snippet}

<svg
  width={size}
  height={size}
  viewBox="0 0 24 24"
  fill="none"
  stroke="currentColor"
  stroke-width="2"
  stroke-linecap="round"
  stroke-linejoin="round"
  aria-hidden="true"
>
  {#if name === 'phone'}
    {@render handset()}
  {:else if name === 'hangup'}
    <g transform="rotate(135 12 12)">{@render handset()}</g>
  {:else if name === 'mic'}
    {@render mic()}
  {:else if name === 'mic-off'}
    {@render mic()}<path d="M3 3l18 18" />
  {:else if name === 'video'}
    {@render camera()}
  {:else if name === 'video-off'}
    {@render camera()}<path d="M3 3l18 18" />
  {:else if name === 'video-add'}
    {@render camera()}<path d="M8.5 9.5v5M6 12h5" />
  {:else if name === 'video-cancel'}
    {@render camera()}<path d="m6.5 10 4 4M10.5 10l-4 4" />
  {:else if name === 'screen-share'}
    {@render monitor()}<path d="M12 13V7M9.5 9.5 12 7l2.5 2.5" />
  {:else if name === 'screen-stop'}
    {@render monitor()}<path d="m9.5 7.5 5 5M14.5 7.5l-5 5" />
  {:else if name === 'landscape'}
    <rect x="2" y="6" width="20" height="12" rx="2" />
  {:else if name === 'portrait'}
    <rect x="6" y="2" width="12" height="20" rx="2" />
  {:else if name === 'fullscreen'}
    <path d="M3 9V3h6M15 3h6v6M21 15v6h-6M9 21H3v-6" />
  {:else if name === 'fullscreen-exit'}
    <path d="M9 3v6H3M21 9h-6V3M15 21v-6h6M3 15h6v6" />
  {:else if name === 'detach'}
    <path d="M14 3h7v7M21 3l-9 9M18 14v5a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h5" />
  {:else if name === 'dock'}
    <rect x="2" y="4" width="20" height="16" rx="2" /><rect x="12" y="12" width="6" height="4" />
  {:else if name === 'minus'}
    <path d="M5 12h14" />
  {:else if name === 'plus'}
    <path d="M12 5v14M5 12h14" />
  {:else if name === 'check'}
    <path d="m4 12.5 5 5L20 6.5" />
  {:else if name === 'close'}
    <path d="M6 6l12 12M18 6 6 18" />
  {/if}
</svg>
