<script lang="ts" module>
  // The desktop's harness marks (pickers.rs harness_brand_icon), from
  // crates/ui/assets/icons: Claude keeps its orange and Muse its blue, the
  // rest take the text's colour. A harness without one shows none.
  const marks = import.meta.glob<string>("./marks/*.svg", { query: "?raw", import: "default", eager: true });
  const FILE: Record<string, string> = {
    "claude-code": "claude", codex: "openai", cursor: "cursor", devin: "devin", grok: "grok", hermes: "hermes",
    pi: "pi", opencode: "opencode", antigravity: "antigravity", muse: "muse", zcode: "zcode",
  };
  const BRAND: Record<string, string> = { "claude-code": "#D97757", muse: "#0081FB" };
</script>

<script lang="ts">
  let { harness }: { harness: string } = $props();
  const svg = $derived(marks[`./marks/${FILE[harness]}.svg`]);
</script>

{#if svg}<span class="mark" style:color={BRAND[harness]}>{@html svg}</span>{/if}

<style lang="postcss">
  .mark {
    display: inline-flex;
    flex: none;
    width: 12px;
    height: 12px;

    & :global(svg) {
      width: 100%;
      height: 100%;
    }
  }
</style>
