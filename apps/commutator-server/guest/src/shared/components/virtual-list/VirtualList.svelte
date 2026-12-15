<script lang="ts" generics="T">
  // Only the rows near the viewport are in the page, each placed with a
  // transform; the scroll element stays the page's own (a native scrollbar),
  // the list a sizer of the whole height in it. Rows are measured as they
  // render. Rows coming in above (older messages) leave what's on screen
  // where it is.
  import { onMount, tick, type Snippet } from "svelte";
  import {
    Virtualizer,
    elementScroll,
    measureElement,
    observeElementOffset,
    observeElementRect,
  } from "@tanstack/virtual-core";

  let {
    items,
    key,
    scroller,
    offset = 0,
    row,
  }: {
    items: T[];
    key: (item: T) => string;
    scroller: HTMLElement;
    /** How far the list starts from the scroller's top. */
    offset?: number;
    row: Snippet<[T]>;
  } = $props();

  let rows = $state<ReturnType<Virtualizer<HTMLElement, HTMLElement>["getVirtualItems"]>>([]);
  let total = $state(0);

  const options = () => ({
    count: items.length,
    getItemKey: (index: number) => key(items[index]),
    getScrollElement: () => scroller,
    estimateSize: () => 96,
    overscan: 6,
    scrollMargin: offset,
    observeElementRect,
    observeElementOffset,
    scrollToFn: elementScroll,
    measureElement,
    onChange: (instance: Virtualizer<HTMLElement, HTMLElement>) => {
      rows = instance.getVirtualItems();
      total = instance.getTotalSize();
    },
  });
  const virtualizer = new Virtualizer<HTMLElement, HTMLElement>(options());

  let firstKey: string | undefined;
  $effect.pre(() => {
    // The row at the top of the screen, and how far into it the screen is.
    const top = scroller.scrollTop;
    const seen = firstKey !== undefined && items.length && key(items[0]) !== firstKey
      ? virtualizer.getVirtualItems().find((row) => row.end > top)
      : undefined;
    virtualizer.setOptions(options());
    virtualizer._willUpdate();
    firstKey = items.length ? key(items[0]) : undefined;
    rows = virtualizer.getVirtualItems();
    total = virtualizer.getTotalSize();
    if (seen) {
      // Once the sizer has its new height.
      const start = virtualizer.measurementsCache.find((row) => row.key === seen.key)?.start;
      if (start !== undefined) tick().then(() => (scroller.scrollTop = start + (top - seen.start)));
    }
  });
  onMount(() => virtualizer._didMount());

  const measure = (node: HTMLElement) => {
    virtualizer.measureElement(node);
  };
</script>

<div class="sizer" style:height="{total}px">
  {#each rows as item (item.key)}
    <div class="row" data-index={item.index} use:measure style:transform="translateY({item.start - offset}px)">
      {@render row(items[item.index])}
    </div>
  {/each}
</div>

<style lang="postcss">
  .sizer {
    position: relative;
    width: 100%;
  }
  .row {
    position: absolute;
    top: 0;
    left: 0;
    width: 100%;
  }
</style>
