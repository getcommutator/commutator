<script lang="ts" module>
  // Open tool lists by message, so one scrolled away and back stays open.
  const opened = new Set<string>();

  // Opened as it was left, once: after that only the reader opens and closes
  // it. Set on every frame, a reply streaming many frames a second would
  // close it again before its toggle could say it was open.
  function remembered(node: HTMLDetailsElement, id: string) {
    node.open = opened.has(id);
    node.addEventListener("toggle", () => (node.open ? opened.add(id) : opened.delete(id)));
  }
</script>

<script lang="ts">
  import type { Message } from "@/shared/api/types";
  import { prose } from "@/shared/helpers/prose";
  import { Icon } from "@/shared/components/icon";
  import { Shots } from "../shots";

  let { message: m }: { message: Message } = $props();
</script>

{#snippet body(cls: string)}
  {#if m.html != null}<div class="prose" use:prose={m.html}></div>{:else}<div class={cls}>{m.text}</div>{/if}
{/snippet}

{#if m.role === "user"}
  <div class="msg user">
    {#if m.images?.length}<Shots images={m.images} end />{/if}
    {#if m.text || m.guest}
      <div class="bubble" class:guest={m.guest}>
        <!-- A guest's message: their name as a badge on the bubble's corner, as the host's app shows it. -->
        {#if m.guest}<span class="chip"><Icon name="user" />{m.guest}</span>{/if}
        {@render body("")}
      </div>
    {/if}
  </div>
{:else}
  <div class="msg">
    {#if m.tools?.length}
      <details class="tools" use:remembered={m.id}>
        <summary>{m.tools.length === 1 ? "1 tool call" : m.tools.length + " tool calls"}</summary>
        <ol>{#each m.tools as tool}<li>{tool}</li>{/each}</ol>
      </details>
    {/if}
    {#if m.images?.length}<Shots images={m.images} />{/if}
    {#if m.text}{@render body("prose")}{/if}
    {#if m.status === "aborted"}<div class="meta">Stopped</div>{/if}
  </div>
{/if}

<style lang="postcss">
  /* The person's in a bubble on the right, the agent's as prose. Rows are
     measured for the virtual list, so their spacing is padding. */
  .msg {
    display: flow-root;
    padding: 0 0 22px;

    &.user {
      display: flex;
      flex-direction: column;
      align-items: flex-end;
    }
  }
  .bubble {
    max-width: min(80%, 560px);
    background: var(--raised);
    border-radius: 18px;
    padding: 9px 16px;
    overflow-wrap: anywhere;

    &.guest {
      position: relative;
      margin-top: 12px;
    }
  }
  /* Its rounded left end centred on the bubble's corner. */
  .chip {
    position: absolute;
    top: 0;
    left: 0;
    transform: translate(-10px, -50%);
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 0 8px 0 6px;
    height: 20px;
    border-radius: 10px;
    background: var(--card);
    border: 1px solid var(--line);
    color: var(--muted);
    font-size: 12px;
    white-space: nowrap;
  }
  .meta {
    font-size: 12px;
    color: var(--faint);
    margin-top: 6px;
    padding: 0 4px;
  }
  .tools {
    margin: 0 0 12px;
    color: var(--muted);
    font-size: 14px;

    & summary {
      list-style: none;
      display: inline-flex;
      align-items: center;
      gap: 6px;
      padding: 2px 0;
      user-select: none;

      &::-webkit-details-marker {
        display: none;
      }
      &::before {
        content: "";
        width: 6px;
        height: 6px;
        border: solid currentColor;
        border-width: 0 1.5px 1.5px 0;
        transform: rotate(-45deg);
        margin: 0 4px 0 2px;
        transition: transform 0.15s;
      }
      &:hover {
        color: var(--text);
      }
    }
    &[open] summary::before {
      transform: rotate(45deg);
      margin-top: -3px;
    }
    & ol {
      list-style: none;
      margin: 6px 0 0 4px;
      padding: 0 0 0 14px;
      border-left: 1px solid var(--line);
      font: 12.5px/1.7 var(--mono);
      color: var(--faint);
    }
    & li {
      overflow-wrap: anywhere;
    }
  }
  @supports (corner-shape: squircle) {
    .bubble {
      corner-shape: var(--squircle);
      border-radius: calc(18px * var(--squircle-scale));
    }
  }
</style>
