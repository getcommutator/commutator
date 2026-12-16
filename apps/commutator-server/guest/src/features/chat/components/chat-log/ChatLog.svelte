<script lang="ts">
  import { chatModel } from "@/features/chat/model";
  import { VirtualList } from "@/shared/components/virtual-list";
  import { Message } from "../message";
  import { Working } from "../working";

  let { scroller }: { scroller: HTMLElement } = $props();

  const { view } = chatModel;
  const TOP = 28; // the log's top padding, above the rows

  const messages = $derived($view?.messages ?? []);
  // The desktop's working line under the live reply, timed from the message
  // that started the turn.
  const live = $derived(messages.findIndex((m) => m.status === "streaming"));
  // An engine from before message times: from when the page saw the reply.
  const seen = new Map<string, number>();
  const since = $derived.by(() => {
    if (live < 0) return 0;
    const at = (messages.slice(0, live).findLast((m) => m.role === "user") ?? messages[live]).at;
    if (Number.isFinite(at)) return at;
    const id = messages[live].id;
    if (!seen.has(id)) seen.set(id, Date.now());
    return seen.get(id)!;
  });

  // Whether the view follows the newest message (the reader is at the bottom).
  let stick = true;
  let last = 0;
  const toBottom = () => {
    if (stick) scroller.scrollTop = scroller.scrollHeight;
  };
  // Rows grow as they're measured, stream and load their pictures.
  const grows = (node: HTMLElement) => {
    const observer = new ResizeObserver(toBottom);
    observer.observe(node);
    return { destroy: () => observer.disconnect() };
  };
  // Only the reader scrolling up lets go of the bottom: the list moves itself
  // as it measures rows, and the page does on new messages.
  $effect(() => {
    const onscroll = () => {
      const top = scroller.scrollTop;
      if (scroller.scrollHeight - top - scroller.clientHeight < 80) stick = true;
      else if (top < last) stick = false;
      last = top;
      if (!stick && top < 600) chatModel.loadOlder();
    };
    scroller.addEventListener("scroll", onscroll, { passive: true });
    return () => scroller.removeEventListener("scroll", onscroll);
  });
</script>

<div class="log" style:padding-top="{TOP}px" use:grows>
  <VirtualList items={messages} key={(m) => m.id} {scroller} offset={TOP}>
    {#snippet row(message)}<Message {message} />{/snippet}
  </VirtualList>
  {#if live >= 0}<Working {since} flavour={Number.isFinite($view?.flavour) ? $view!.flavour : 0} />{/if}
</div>

<style lang="postcss">
  .log {
    padding-bottom: 12px;
  }
</style>
