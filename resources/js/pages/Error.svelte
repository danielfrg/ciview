<script lang="ts">
  let { error }: { error: { status: number; message: string } } = $props();
</script>

<main>
  <header class="page-header">
    <div class="page-brand"><h1>CI View</h1></div>
  </header>
  <p role="alert">{error.status}: {error.message}</p>
  <a href="/">Back to the overview</a>
</main>
