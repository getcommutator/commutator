<script lang="ts">
  import { composerModel } from "@/features/composer/model";
  import { Icon } from "@/shared/components/icon";

  const { staged } = composerModel;
</script>

{#if $staged.length}
  <div class="staged">
    {#each $staged as f (f.id)}
      <div class="tile" class:uploading={f.state === "uploading"} class:failed={f.state === "failed"} style:--p="{f.progress}%" title={f.file.name}>
        {#if f.url}<img src={f.url} alt={f.file.name}>{:else}<span class="name">{f.file.name}</span>{/if}
        <!-- A drawn cross: a text × sits off-centre in its circle by the font's metrics. -->
        <button type="button" class="x" aria-label="Remove {f.file.name}" onclick={() => composerModel.unstage(f.id)}><Icon name="close" /></button>
      </div>
    {/each}
  </div>
{/if}

<style lang="postcss">
  .staged {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    margin: 0 0 10px;
  }
  .tile {
    position: relative;
    height: 56px;
    border-radius: 12px;
    border: 1px solid var(--line);
    background: var(--raised);
    overflow: hidden;
    display: flex;
    align-items: center;

    & img {
      height: 100%;
      width: 56px;
      object-fit: cover;
      display: block;
    }
    &.uploading::after {
      content: "";
      position: absolute;
      inset: 0;
      background: linear-gradient(90deg, rgba(127, 127, 127, 0.25) var(--p, 0%), transparent var(--p, 0%));
    }
    &.failed {
      border-color: var(--caution);
    }
  }
  .name {
    padding: 0 30px 0 12px;
    max-width: 200px;
    font-size: 13px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .x {
    position: absolute;
    top: 4px;
    right: 4px;
    width: 20px;
    height: 20px;
    padding: 0;
    border-radius: 50%;
    border: 0;
    background: rgba(0, 0, 0, 0.55);
    color: #fff;
    display: grid;
    place-items: center;
  }
  @supports (corner-shape: squircle) {
    .tile {
      corner-shape: var(--squircle);
      border-radius: calc(12px * var(--squircle-scale));
    }
  }
</style>
