<script lang="ts">
  import NetworkIcon from '$lib/components/NetworkIcon.svelte';
  import { CONNECTOR_COLORS } from '$lib/types';

  /** A network's logo on its brand colour, or on `color` when the person picked their own. */
  let { connectorId, color, size = 32 }: { connectorId: string; color?: string; size?: number } = $props();

  const background = $derived(
    color ??
      (connectorId === 'instagram'
        ? 'linear-gradient(45deg, #FEDA75, #FA7E1E 25%, #D62976 50%, #962FBF 75%, #4F5BD5)'
        : (CONNECTOR_COLORS[connectorId] ?? '#71717a'))
  );
</script>

<span class="tile" style:background style:width="{size}px" style:height="{size}px" style:border-radius="{size * 0.26}px">
  <NetworkIcon {connectorId} size={Math.round(size * 0.6)} />
</span>

<style>
  .tile {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
    color: #fff;
  }
</style>
