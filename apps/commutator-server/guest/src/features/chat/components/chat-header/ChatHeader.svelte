<script lang="ts">
  import { chatModel } from "@/features/chat/model";

  const { view, route, hostOffline } = chatModel;

  // ponytail: time only; a link lasts at most 24 hours.
  const until = $derived($view ? new Date($view.expiresAt).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }) : "");
  const direct = $derived($route === "direct");
  const status = $derived(
    $hostOffline ? "Host offline" : $view ? `as ${$view.guestName} · until ${until}${direct ? " · direct" : ""}` : "",
  );

  $effect(() => {
    document.title = ($view?.title ?? "Shared chat") + " · Commutator";
  });
</script>

<header>
  <a href="/" target="_blank" rel="noopener" title="Commutator"><img src="/icon.png" alt="Commutator"></a>
  <h1>{$view?.title ?? "Shared chat"}</h1>
  <small title={direct ? "Straight to the host's computer, end to end encrypted" : undefined}>{status}</small>
</header>

<style lang="postcss">
  header {
    flex: none;
    height: 44px;
    padding: 0 16px;
    display: flex;
    align-items: center;
    gap: 10px;
    border-bottom: 1px solid var(--line);

    & a {
      display: flex;
    }
    & img {
      width: 18px;
      height: 18px;
      border-radius: 4px;
    }
    & h1 {
      flex: 1;
      margin: 0;
      font-size: 14px;
      font-weight: 500;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    & small {
      color: var(--faint);
      font-size: 12.5px;
      white-space: nowrap;
    }
  }
</style>
