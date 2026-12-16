<script lang="ts" module>
  const icons = import.meta.glob<string>("./icons/*.svg", { query: "?raw", import: "default", eager: true });
  export type IconName = "user" | "clock" | "trash" | "close" | "paperclip" | "send" | "folder" | "branch";
</script>

<script lang="ts">
  let { name }: { name: IconName } = $props();
</script>

<span class="icon">{@html icons[`./icons/${name}.svg`]}</span>

<style lang="postcss">
  .icon {
    display: inline-flex;
    flex: none;

    & :global(svg) {
      display: block;
    }
  }
</style>
