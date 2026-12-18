<script lang="ts">
  import { chatModel } from "@/features/chat/model";
  import { me, signInUrl, type Me } from "@/shared/api/link";

  let name = $state("");
  let account = $state<Me | null>(null);
  let typing = $state(false);
  let input = $state<HTMLInputElement>();
  me.then((m) => (account = m));
  $effect(() => input?.focus());

  // Signed in with a name: one button. The relay tells the host who it is,
  // whatever name the page sends.
  const asAccount = $derived(!!account?.name && !typing);

  function submit(event: SubmitEvent) {
    event.preventDefault();
    chatModel.join(asAccount ? account!.name! : name, asAccount);
  }
</script>

<form class="join" onsubmit={submit}>
  {#if asAccount && account?.picture}
    <img class="avatar" src={account.picture} alt="" referrerpolicy="no-referrer">
  {:else}
    <img src="/icon.png" alt="">
  {/if}
  <h2>Join the shared chat</h2>
  <p>The host sees your messages before the agent does. This link works in one browser for 24 hours.</p>
  {#if asAccount}
    <button>Join as {account!.name}</button>
    <button type="button" class="link" onclick={() => (typing = true)}>Use another name</button>
  {:else}
    <input bind:this={input} bind:value={name} maxlength="40" placeholder="Your name" autocomplete="name" required>
    <button>Join</button>
    {#if !account}
      <div class="or">or</div>
      <a class="provider" href={signInUrl("google")}>Continue with Google</a>
      <a class="provider apple" href={signInUrl("apple")}>Sign in with Apple</a>
    {/if}
  {/if}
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
    & .avatar {
      border-radius: 50%;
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
    & button,
    & .provider {
      display: block;
      width: 100%;
      margin-top: 10px;
      border: 0;
      border-radius: 12px;
      padding: 10px;
      background: var(--accent);
      color: var(--on-accent);
      font: inherit;
      font-weight: 500;
      text-decoration: none;
      box-sizing: border-box;
    }
    & .provider {
      background: var(--card);
      color: var(--text);
      border: 1px solid var(--line);
    }
    & .provider.apple {
      background: #000;
      color: #fff;
      border-color: #000;
    }
    & .link {
      background: none;
      color: var(--muted);
      font-size: 14px;
    }
    & .or {
      margin: 14px 0 4px;
      color: var(--muted);
      font-size: 13px;
    }
  }
  @supports (corner-shape: squircle) {
    .join input,
    .join button,
    .join .provider {
      corner-shape: var(--squircle);
      border-radius: calc(12px * var(--squircle-scale));
    }
  }
</style>
