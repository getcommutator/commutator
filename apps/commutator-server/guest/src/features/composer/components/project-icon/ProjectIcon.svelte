<script lang="ts" module>
  // The desktop's project icon (shell/project_icon.rs): the repo's own
  // artwork, else its initial on a tile in one of eight tones (dark, light),
  // picked by the host from the project's folder.
  const TONES: [string, string][] = [
    ["#94a3b8", "#475569"], ["#93c5fd", "#2563eb"], ["#c4b5fd", "#7c3aed"], ["#fda4af", "#be123c"],
    ["#fcd34d", "#a16207"], ["#6ee7b7", "#047857"], ["#5eead4", "#0f766e"], ["#fdba74", "#c2410c"],
  ];
</script>

<script lang="ts">
  import { chatModel } from "@/features/chat/model";

  let { name, icon, tone }: { name: string; icon?: string | null; tone: number } = $props();
  const [dark, light] = $derived(TONES[tone % TONES.length] ?? TONES[0]);
</script>

{#if icon}
  {#await chatModel.picture(icon) then src}<img {src} alt="">{/await}
{:else}
  <span class="tile" style:--dark={dark} style:--light={light}>{(name.trim()[0] ?? "?").toUpperCase()}</span>
{/if}

<style lang="postcss">
  img,
  .tile {
    flex: none;
    width: 14px;
    height: 14px;
    border-radius: 3px;
  }
  img {
    object-fit: contain;
  }
  .tile {
    --tone: var(--dark);
    display: grid;
    place-items: center;
    background: color-mix(in srgb, var(--tone) 8%, transparent);
    color: color-mix(in srgb, var(--tone) 85%, transparent);
    font: 500 9px/13px var(--mono);
  }
  @media (prefers-color-scheme: light) {
    .tile {
      --tone: var(--light);
    }
  }
</style>
