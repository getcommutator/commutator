<script lang="ts">
  // Above the composer, a step narrower and tucked under its top edge: the
  // guests' messages the host hasn't let through yet (each can take back
  // their own), then the chat's queue, waiting for the agent.
  import { chatModel } from "@/features/chat/model";
  import { composerModel } from "@/features/composer/model";
  import { Icon } from "@/shared/components/icon";
  import { count, oneLine } from "@/shared/helpers/format";

  const { view } = chatModel;
  const requests = $derived($view?.requests ?? []);
  const queued = $derived($view?.queue ?? []);
</script>

{#if requests.length || queued.length}
  <div class="tray">
    {#if requests.length}
      <div class="head"><Icon name="user" /><span><b>Waiting for the host</b> · {count(requests.length, "message", "messages")}</span></div>
      {#each requests as r (r.id)}
        <div class="row" title={r.text}>
          <span class="line">{#if r.mine === false}<span class="files">{r.name + ": "}</span>{/if}{oneLine(r.text)}{#if r.attachments?.length}<span class="files">{(r.text ? " · " : "") + r.attachments.join(", ")}</span>{/if}</span>
          {#if r.mine !== false}
            <button type="button" class="take" title="Take back" aria-label="Take back" onclick={() => composerModel.cancelRequest(r.id)}><Icon name="trash" /></button>
          {/if}
        </div>
      {/each}
    {/if}
    {#if queued.length}
      <div class="head"><Icon name="clock" /><span><b>Queued</b> · {count(queued.length, "message", "messages")}</span></div>
      {#each queued as q (q.id)}
        <div class="row" title={q.text}>
          <span class="line">{#if q.guest}<span class="files">{q.guest + ": "}</span>{/if}{oneLine(q.text)}{#if q.files}<span class="files">{(q.text ? " · " : "") + count(q.files, "file", "files")}</span>{/if}</span>
        </div>
      {/each}
    {/if}
  </div>
{/if}

<style lang="postcss">
  .tray {
    position: relative;
    z-index: 1;
    margin: 0 14px -18px;
    padding: 4px 4px 22px;
    background: var(--card);
    border: 1px solid var(--line);
    border-bottom: 0;
    border-radius: 16px 16px 0 0;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 8px;
    height: 30px;
    padding: 0 10px;
    font-size: 13px;
    color: var(--faint);

    & :global(svg) {
      color: var(--muted);
    }
    & b {
      font-weight: 500;
      color: var(--text);
    }
  }
  .row {
    display: flex;
    align-items: center;
    gap: 6px;
    height: 30px;
    padding: 0 4px 0 32px;
    border-radius: 8px;
    font-size: 13.5px;

    &:hover {
      background: var(--raised);
    }
  }
  .line {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .files {
    color: var(--faint);
  }
  .take {
    flex: none;
    width: 26px;
    height: 26px;
    display: grid;
    place-items: center;
    border: 0;
    border-radius: 7px;
    background: none;
    color: var(--faint);

    &:hover {
      background: var(--raised);
      color: var(--text);
    }
  }
  @supports (corner-shape: squircle) {
    .tray {
      corner-shape: var(--squircle);
      border-radius: calc(16px * var(--squircle-scale)) calc(16px * var(--squircle-scale)) 0 0;
    }
  }
</style>
