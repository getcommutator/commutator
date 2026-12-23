<script lang="ts">
  import { chatModel } from "@/features/chat/model";
  import { me, signInUrl, type Me } from "@/shared/api/link";

  const { joining } = chatModel;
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
    <button disabled={$joining}>{$joining ? "Joining…" : `Join as ${account!.name}`}</button>
    <button type="button" class="link" onclick={() => (typing = true)}>Use another name</button>
  {:else}
    <input bind:this={input} bind:value={name} maxlength="40" placeholder="Your name" autocomplete="name" required>
    <button disabled={$joining}>{$joining ? "Joining…" : "Join"}</button>
    {#if !account}
      <div class="or">or</div>
      <!-- ponytail: same marks as web.rs GOOGLE/APPLE -->
      <a class="provider" href={signInUrl("google")}>
        <svg viewBox="0 0 48 48" aria-hidden="true"><path fill="#EA4335" d="M24 9.5c3.54 0 6.71 1.22 9.21 3.6l6.85-6.85C35.9 2.38 30.47 0 24 0 14.62 0 6.51 5.38 2.56 13.22l7.98 6.19C12.43 13.72 17.74 9.5 24 9.5z"/><path fill="#4285F4" d="M46.98 24.55c0-1.57-.15-3.09-.38-4.55H24v9.02h12.94c-.58 2.96-2.26 5.48-4.78 7.18l7.73 6c4.51-4.18 7.09-10.36 7.09-17.65z"/><path fill="#FBBC05" d="M10.53 28.59c-.48-1.45-.76-2.99-.76-4.59s.27-3.14.76-4.59l-7.98-6.19C.92 16.46 0 20.12 0 24c0 3.88.92 7.54 2.56 10.78l7.97-6.19z"/><path fill="#34A853" d="M24 48c6.48 0 11.93-2.13 15.89-5.81l-7.73-6c-2.15 1.45-4.92 2.3-8.16 2.3-6.26 0-11.57-4.22-13.47-9.91l-7.98 6.19C6.51 42.62 14.62 48 24 48z"/></svg>
        Continue with Google
      </a>
      <a class="provider apple" href={signInUrl("apple")}>
        <svg class="apple-mark" viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" d="M12.152 6.896c-.948 0-2.415-1.078-3.96-1.04-2.04.027-3.91 1.183-4.961 3.014-2.117 3.675-.546 9.103 1.519 12.09 1.013 1.454 2.208 3.09 3.792 3.039 1.52-.065 2.09-.987 3.935-.987 1.831 0 2.35.987 3.96.948 1.637-.026 2.676-1.48 3.676-2.948 1.156-1.688 1.636-3.325 1.662-3.415-.039-.013-3.182-1.221-3.22-4.857-.026-3.04 2.48-4.494 2.597-4.559-1.429-2.09-3.623-2.324-4.39-2.376-2-.156-3.675 1.09-4.61 1.09zM15.53 3.83c.843-1.012 1.4-2.427 1.245-3.83-1.207.052-2.662.805-3.532 1.818-.78.896-1.454 2.338-1.273 3.714 1.338.104 2.715-.688 3.559-1.701"/></svg>
        Sign in with Apple
      </a>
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
    & button:disabled {
      opacity: 0.6;
    }
    & .provider {
      display: flex;
      align-items: center;
      justify-content: center;
      gap: 10px;
      background: var(--card);
      color: var(--text);
      border: 1px solid var(--line);
    }
    & .provider.apple {
      background: #000;
      color: #fff;
      border-color: #000;
    }
    & .provider svg {
      width: 16px;
      height: 16px;
    }
    & .provider .apple-mark {
      width: 15px;
      height: 18px;
      margin-top: -2px;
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
