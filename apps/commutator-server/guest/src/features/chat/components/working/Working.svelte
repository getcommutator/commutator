<script lang="ts" module>
  // The desktop's working trailer (transcript.rs render_working_trailer):
  // the 3×3 gradient spinner, a flavour word that turns every 7 seconds and
  // the turn's timer, both rolling as they change.
  const WORDS = ["Commutatoring", "Thinking", "Pondering", "Scheming", "Brewing", "Weaving", "Tinkering",
    "Musing", "Composing", "Sifting", "Untangling", "Distilling", "Sketching", "Plotting", "Riffing",
    "Combobulating", "Percolating", "Marinating", "Noodling", "Puzzling", "Conjuring"];
  const TINTS = ["#B6D3EF", "#EDB185", "#F888A0"];
  // The wave rises from the bottom row (gspin_cell_phase).
  const CELLS = [0, 1, 2].flatMap((r) =>
    [0, 1, 2].map((c) => ({ tint: TINTS[r], delay: -Math.round(((2 - r + Math.abs(c - 1)) / 4) * 750) })),
  );
</script>

<script lang="ts">
  import { RollText } from "@/shared/components/roll-text";
  import { elapsed } from "@/shared/helpers/format";

  /** since: when the turn began (ms); flavour: the chat's word seed. */
  let { since, flavour }: { since: number; flavour: number } = $props();

  let now = $state(Date.now());
  $effect(() => {
    const tick = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(tick);
  });
  const secs = $derived(Math.max(0, Math.floor((now - since) / 1000)));
  const word = $derived(WORDS[(flavour + Math.floor(secs / 7)) % WORDS.length] + "…");
</script>

<div class="working">
  <span class="gspin">
    {#each CELLS as cell}<i style:background={cell.tint} style:animation-delay="{cell.delay}ms"></i>{/each}
  </span>
  <!-- A new turn starts both labels afresh, without a roll. -->
  {#key `${since}:${flavour}`}
    <span class="word"><RollText text={word} /></span>
    <span class="timer"><RollText text={elapsed(secs)} /></span>
  {/key}
</div>

<style lang="postcss">
  .working {
    position: relative;
    display: flex;
    align-items: center;
    gap: 8px;
    margin-top: -22px;
    padding: 16px 0 12px;
    font-size: 11px;
    line-height: 1.4;
  }
  .gspin {
    display: grid;
    grid-template-columns: repeat(3, 2.5px);
    gap: 1.25px;
    flex: none;

    & i {
      width: 2.5px;
      height: 2.5px;
      border-radius: 50%;
      animation: gspin 750ms linear infinite;
    }
  }
  @keyframes gspin {
    0% { opacity: 1; }
    45% { opacity: 0.1; }
    92% { opacity: 0.1; }
    100% { opacity: 1; }
  }
  @media (prefers-reduced-motion: reduce) {
    .gspin i {
      animation: gspin-calm 2.4s ease-in-out infinite;
      animation-delay: 0s !important;
    }
  }
  @keyframes gspin-calm {
    0%, 100% { opacity: 0.6; }
    50% { opacity: 0.8; }
  }
  .word {
    font-size: 12px;
    color: var(--muted);
  }
  .timer {
    color: var(--faint);
    position: relative;
    top: 1px;
  }
</style>
