<script lang="ts">
  import { chatModel } from "@/features/chat/model";
  import { ChatHeader } from "@/features/chat/components/chat-header";
  import { ChatLog } from "@/features/chat/components/chat-log";
  import { JoinForm } from "@/features/chat/components/join-form";
  import { Composer } from "@/features/composer/components/composer";
  import { Tray } from "@/features/composer/components/tray";

  const { phase, note, view, hostOffline } = chatModel;
  let scroller = $state<HTMLElement>();
</script>

<ChatHeader />
<!-- The footer lives in main, sticky at its bottom: the chat scrolls under the
     composer, fading out above it, and its last line still clears it. -->
<main bind:this={scroller}>
  <div class="wrap">
    {#if $phase === "join"}<JoinForm />{/if}
    {#if scroller && $view?.messages.length && $phase !== "ended"}<ChatLog {scroller} />{/if}
    {#if $hostOffline}
      <p class="note">The host's computer is offline. Retrying…</p>
    {:else if $note}
      <p class="note">{$note}</p>
    {/if}
  </div>
  {#if $phase === "chat"}
    <footer>
      <div class="wrap">
        <Tray />
        <div class="zone"><Composer /></div>
      </div>
    </footer>
  {/if}
</main>

<style lang="postcss">
  main {
    flex: 1;
    overflow-y: auto;
    overflow-x: hidden;
    /* The list keeps its own place as rows come in above. */
    overflow-anchor: none;
    display: flex;
    flex-direction: column;

    & > .wrap:first-child {
      flex: 1 0 auto;
      width: 100%;
    }
  }
  .note {
    color: var(--faint);
    text-align: center;
    padding: 40px 0;
    margin: 0;
  }
  footer {
    position: sticky;
    bottom: 0;
    flex: none;
  }
  /* Only the composer has the page under it: the chat fades out above its
     top edge, edge to edge, and the tray above stays on the chat. */
  .zone {
    position: relative;
    padding-bottom: 14px;

    &::before {
      content: "";
      position: absolute;
      top: -28px;
      bottom: 0;
      left: -100vw;
      right: -100vw;
      background: linear-gradient(to bottom, transparent, var(--bg) 28px);
    }
  }
</style>
