<script lang="ts">
  import EmptyState from "@/components/EmptyState.svelte";
  import RunnerPanel from "@/components/ci/RunnerPanel.svelte";
  import type { RunnerScope } from "$lib/ci";
  let { scopes, now, loading }: { scopes: RunnerScope[]; now: number; loading: boolean } = $props();
</script>

{#if scopes.length}
  <RunnerPanel {scopes} {now} />
{:else if !loading}
  <div class="workflow-state empty-state">
    <EmptyState
      title="No runners configured"
      description="Add a [[runners]] scope to the configuration to watch self-hosted runners."
    />
  </div>
{/if}
