<script lang="ts" module>
  // The desktop's roll_text: what changed in a label rolls, old glyphs rising
  // out as new ones rise in (550ms, travel .35em, scale .6, tilt 2°, blur
  // .1em), staggered left to right over 30% of the time. The ends the old and
  // new text share stay put, and the changed middle pairs glyph by glyph from
  // the right, so a timer's digits roll each in its own place, tabular wide.
  const ROLL_MS = 550;
  type Cell = { key: string; ch: string; out?: string; delay?: number };
</script>

<script lang="ts">
  let { text }: { text: string } = $props();

  let prev: string | null = null;
  let gen = 0;
  const calm = matchMedia("(prefers-reduced-motion: reduce)");

  const cells = $derived.by((): Cell[] => {
    const a = prev === null ? null : [...prev], b = [...text];
    prev = text;
    gen++;
    if (!a || calm.matches) return [{ key: `${gen}`, ch: text }];
    let p = 0;
    while (p < a.length && p < b.length && a[p] === b[p]) p++;
    let s = 0;
    while (s < a.length - p && s < b.length - p && a[a.length - 1 - s] === b[b.length - 1 - s]) s++;
    const was = a.slice(p, a.length - s), now = b.slice(p, b.length - s);
    const n = Math.max(was.length, now.length);
    const rolled = Array.from({ length: n }, (_, i): Cell => ({
      key: `${gen}:${i}`,
      ch: now[now.length - n + i] ?? "",
      out: was[was.length - n + i],
      delay: Math.round((i / Math.max(n, 1)) * 0.3 * ROLL_MS),
    }));
    return [
      { key: `${gen}:p`, ch: b.slice(0, p).join("") },
      ...rolled,
      { key: `${gen}:s`, ch: b.slice(b.length - s).join("") },
    ];
  });
</script>

<span class="roll">{#each cells as cell (cell.key)}{#if cell.delay === undefined}{cell.ch}{:else}<span class="slot">{#if cell.out}<span class="glyph out" style:animation-delay="{cell.delay}ms">{cell.out}</span>{/if}{#if cell.ch}<span class="glyph in" style:animation-delay="{cell.delay}ms">{cell.ch}</span>{/if}</span>{/if}{/each}</span>

<style lang="postcss">
  .roll {
    white-space: pre;
    font-variant-numeric: tabular-nums;
  }
  .slot {
    position: relative;
    display: inline-block;
  }
  .glyph {
    display: inline-block;
    white-space: pre;
    animation: 550ms cubic-bezier(0.22, 1, 0.36, 1) both;
  }
  .in {
    animation-name: rise-in;
  }
  /* The old glyph leaves from the slot the new one takes. */
  .out {
    position: absolute;
    left: 0;
    right: 0;
    text-align: center;
    animation-name: rise-out;
  }
  @keyframes rise-in {
    from { transform: translateY(0.35em) scale(0.6) rotate(2deg); opacity: 0; filter: blur(0.1em); }
    to { transform: none; opacity: 1; filter: none; }
  }
  @keyframes rise-out {
    from { transform: none; opacity: 1; filter: none; }
    to { transform: translateY(-0.35em) scale(0.6) rotate(-2deg); opacity: 0; filter: blur(0.1em); }
  }
</style>
