<script lang="ts">
  import { chatModel } from "@/features/chat/model";

  let name = $state("");
  let input: HTMLInputElement;
  $effect(() => input.focus());

  function submit(event: SubmitEvent) {
    event.preventDefault();
    chatModel.join(name);
  }
</script>

<form class="join" onsubmit={submit}>
  <img src="/icon.png" alt="">
  <h2>Join the shared chat</h2>
  <p>The host sees your messages before the agent does. This link works in one browser for 24 hours.</p>
  <input bind:this={input} bind:value={name} maxlength="40" placeholder="Your name" autocomplete="name" required>
  <button>Join</button>
</form>

<style lang="postcss">
  .join {
    max-width: 360px;
    margin: 12vh auto 0;
    text-align: center;

    & img {
      width: 44px;
      height: 44px;
      border-radius: 10px;
    }
    & h2 {
      margin: 16px 0 6px;
      font-size: 19px;
      font-weight: 600;
    }
    & p {
      margin: 0 0 20px;
      color: var(--muted);
      font-size: 14px;
    }
    & input {
      width: 100%;
      font: inherit;
      color: var(--text);
      background: var(--card);
      border: 1px solid var(--line);
      border-radius: 12px;
      padding: 10px 14px;
      outline: 0;
    }
    & button {
      width: 100%;
      margin-top: 10px;
      border: 0;
      border-radius: 12px;
      padding: 10px;
      background: var(--accent);
      color: var(--on-accent);
      font-weight: 500;
    }
  }
  @supports (corner-shape: squircle) {
    .join input,
    .join button {
      corner-shape: var(--squircle);
      border-radius: calc(12px * var(--squircle-scale));
    }
  }
</style>
