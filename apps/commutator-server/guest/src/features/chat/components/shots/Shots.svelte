<script lang="ts">
  import { chatModel } from "@/features/chat/model";
  import type { Image } from "@/shared/api/types";

  let { images, end = false }: { images: Image[]; end?: boolean } = $props();
</script>

<div class="shots" class:end>
  {#each images as image (image.key)}
    {#await chatModel.picture(image.key)}
      <div class="loading">{image.name}</div>
    {:then url}
      <a href={url} target="_blank"><img src={url} alt={image.name}></a>
    {:catch}
      <div class="loading">{image.name} (couldn't load)</div>
    {/await}
  {/each}
</div>

<style lang="postcss">
  .shots {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    margin: 0 0 12px;

    &.end {
      justify-content: flex-end;
      margin: 0 0 6px;
    }
    & a {
      display: block;
      border-radius: 12px;
      overflow: hidden;
      border: 1px solid var(--line);
      background: var(--raised);
    }
    & img {
      display: block;
      max-width: min(100%, 420px);
      max-height: 320px;
    }
  }
  .loading {
    padding: 10px 14px;
    color: var(--faint);
    font-size: 13px;
  }
  @supports (corner-shape: squircle) {
    .shots a {
      corner-shape: var(--squircle);
      border-radius: calc(12px * var(--squircle-scale));
    }
  }
</style>
