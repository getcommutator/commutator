<script lang="ts" module>
  // The desktop's roll_text (crates/ui/src/roll_text.rs), Scritto's roll: the
  // ends the old and new label share stay put, the trailing one sliding to its
  // new place as the width glides (200ms ease-out). The changed middle rolls:
  // old glyphs rise out where they stood and shrink away as new ones rise in
  // from below (550ms cubic-bezier(.22,1,.36,1), travel .35em, scale .6, tilt
  // 2°, blur .1em), each side staggered left to right by x over up to 30% of
  // the time. At rest it is plain text.
  const ROLL = 550;
  const STAGGER = 0.3;
  const GLIDE = "cubic-bezier(.22,1,.36,1)";
  const RESIZE = { duration: 200, easing: "cubic-bezier(0,0,.58,1)" };
  const AWAY = { transform: "translateY(-.35em) scale(.6) rotate(2deg)", opacity: 0, filter: "blur(.1em)" };
  const BELOW = { transform: "translateY(.35em) scale(.6) rotate(2deg)", opacity: 0, filter: "blur(.1em)" };
  const REST = { transform: "none", opacity: 1, filter: "blur(0)" };
  type Roll = { id: number; pre: string; was: string[]; now: string[]; suf: string };

  /** Shared leading and trailing runs, never overlapping in either text. */
  export function split(from: string, to: string): [number, number] {
    const a = [...from], b = [...to];
    let p = 0;
    while (p < a.length && p < b.length && a[p] === b[p]) p++;
    let s = 0;
    while (s < a.length - p && s < b.length - p && a[a.length - 1 - s] === b[b.length - 1 - s]) s++;
    return [p, s];
  }

  /** Delays sweeping left to right across one side's glyphs by their x. */
  function sweep(glyphs: HTMLElement[]): number[] {
    const xs = glyphs.map((g) => g.offsetLeft);
    const min = Math.min(...xs), max = Math.max(...xs);
    const spread = (ROLL * STAGGER * Math.max(xs.length - 1, 0)) / Math.max(xs.length, 1);
    return xs.map((x) => (max > min ? (spread * (x - min)) / (max - min) : 0));
  }
</script>

<script lang="ts">
  import { untrack } from "svelte";

  let { text }: { text: string } = $props();

  const calm = matchMedia("(prefers-reduced-motion: reduce)");
  let last: string | null = null;
  let id = 0;
  let settled = $state(0);
  let node: HTMLSpanElement | undefined = $state();

  // The first sight never rolls; a change mid-roll starts afresh from the
  // label that was showing last.
  const roll = $derived.by((): Roll | null => {
    const from = last;
    last = text;
    if (from === null || from === text || calm.matches) return null;
    const [p, s] = split(from, text);
    const a = [...from], b = [...text];
    return { id: ++id, pre: b.slice(0, p).join(""), was: a.slice(p, a.length - s), now: b.slice(p, b.length - s), suf: b.slice(b.length - s).join("") };
  });

  $effect(() => {
    // The key below gives each roll fresh glyphs; animate them once.
    const box = untrack(() => node);
    if (!roll || !box) return;
    const outs = [...box.querySelectorAll<HTMLElement>(".gone > i")];
    const ins = [...box.querySelectorAll<HTMLElement>(".mid > i")];
    const wide = (el: Element | null) => el?.getBoundingClientRect().width ?? 0;
    const was = wide(box.querySelector(".gone"));
    const now = wide(box.querySelector(".mid"));
    const width = wide(box);
    box.animate([{ width: `${width - now + was}px` }, { width: `${width}px` }], RESIZE);
    box.querySelector(".suf")?.animate([{ transform: `translateX(${was - now}px)` }, { transform: "none" }], RESIZE);
    const ride = (glyphs: HTMLElement[], frames: Keyframe[]) =>
      sweep(glyphs).forEach((delay, i) => glyphs[i].animate(frames, { duration: ROLL, delay, easing: GLIDE, fill: "both" }));
    ride(outs, [REST, AWAY]);
    ride(ins, [BELOW, REST]);
    const done = roll.id;
    const timer = setTimeout(() => (settled = done), ROLL * (1 + STAGGER));
    return () => clearTimeout(timer);
  });
</script>

{#if roll && settled !== roll.id}
  {#key roll.id}
    <span class="roll" bind:this={node}>{roll.pre}<span class="gone">{#each roll.was as ch}<i>{ch}</i>{/each}</span><span class="mid">{#each roll.now as ch}<i>{ch}</i>{/each}</span>{#if roll.suf}<span class="suf">{roll.suf}</span>{/if}</span>
  {/key}
{:else}{text}{/if}

<style lang="postcss">
  /* Clipped to the gliding width, with room for glyphs rolling past the
     line and a halo for the blur. */
  .roll {
    position: relative;
    display: inline-block;
    white-space: pre;
    clip-path: inset(-0.7em -0.3em);
  }
  .roll i {
    display: inline-block;
    font-style: normal;
    white-space: pre;
  }
  /* The old middle stands where it stood: right after the shared start. */
  .gone {
    position: absolute;
    top: 0;
  }
  .suf {
    display: inline-block;
  }
</style>
