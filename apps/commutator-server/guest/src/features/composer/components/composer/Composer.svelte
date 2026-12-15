<script lang="ts">
  // The desktop's composer card: attached files, the input, and a bar with
  // the paperclip and Send. Files come by the picker, paste or drop.
  import { chatModel } from "@/features/chat/model";
  import { composerModel } from "@/features/composer/model";
  import { Icon } from "@/shared/components/icon";
  import { StagedFiles } from "../staged-files";

  const { view } = chatModel;
  const { staged, hint } = composerModel;

  let text = $state("");
  let sending = $state(false);
  let drop = $state(false);
  let area: HTMLTextAreaElement, picker: HTMLInputElement, form: HTMLFormElement;

  const ready = $derived($staged.every((f) => f.state === "done"));
  const can = $derived(!!(text.trim() || $staged.length) && ready && !sending);

  // The input grows with its text, up to its max-height.
  $effect(() => {
    text;
    area.style.height = "auto";
    area.style.height = area.scrollHeight + "px";
  });

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (!can) return;
    sending = true;
    if (await composerModel.send(text.trim())) text = "";
    sending = false;
  }
  const add = (files?: FileList | null) => [...(files ?? [])].forEach(composerModel.stage);
</script>

<form
  class="composer"
  class:drop
  bind:this={form}
  onsubmit={submit}
  ondragover={(e) => { e.preventDefault(); drop = true; }}
  ondragleave={() => (drop = false)}
  ondrop={(e) => { e.preventDefault(); drop = false; add(e.dataTransfer?.files); }}
>
  <StagedFiles />
  <textarea
    bind:this={area}
    bind:value={text}
    rows="1"
    maxlength="8000"
    placeholder="Message the host…"
    onpaste={(e) => { const files = e.clipboardData?.files; if (files?.length) { e.preventDefault(); add(files); } }}
    onkeydown={(e) => { if (e.key === "Enter" && !e.shiftKey && !e.isComposing) { e.preventDefault(); form.requestSubmit(); } }}
  ></textarea>
  <div class="bar">
    <button type="button" class="attach" title="Attach images or files" aria-label="Attach" onclick={() => picker.click()}><Icon name="paperclip" /></button>
    <input type="file" multiple hidden bind:this={picker} onchange={() => { add(picker.files); picker.value = ""; }}>
    <span class="spacer"></span>
    <button class="send" title="Send (Enter)" aria-label="Send" disabled={!can}><Icon name="send" /></button>
  </div>
</form>
<p class="hint">{$hint || ($view?.autoSend ? "Goes straight to the agent" : "The host reads it first")}</p>

<style lang="postcss">
  .composer {
    position: relative;
    z-index: 2;
    background: var(--composer);
    border: 1px solid var(--line);
    border-radius: 24px;
    padding: 12px 10px 8px 16px;
    box-shadow: 0 6px 24px rgba(0, 0, 0, 0.08);

    &.drop {
      border-color: var(--accent);
      border-style: dashed;
    }
  }
  textarea {
    display: block;
    width: 100%;
    min-height: 24px;
    max-height: 40vh;
    margin: 0;
    padding: 0 6px 0 0;
    border: 0;
    outline: 0;
    resize: none;
    background: none;
    color: var(--text);
    font: 15px/24px var(--sans);

    &::placeholder {
      color: var(--faint);
    }
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 8px 0 0 -8px;
  }
  .spacer {
    flex: 1;
  }
  .attach {
    width: 28px;
    height: 28px;
    display: grid;
    place-items: center;
    border: 0;
    border-radius: 50%;
    background: none;
    color: var(--muted);

    &:hover {
      background: var(--raised);
      color: var(--text);
    }
  }
  .send {
    flex: none;
    width: 34px;
    height: 34px;
    border-radius: 50%;
    border: 0;
    background: var(--accent);
    color: var(--on-accent);
    display: grid;
    place-items: center;

    &:disabled {
      opacity: 0.35;
    }
  }
  .hint {
    position: relative;
    z-index: 1;
    margin: 8px 18px 0;
    font-size: 12px;
    color: var(--faint);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  @supports (corner-shape: squircle) {
    .composer {
      corner-shape: var(--squircle);
      border-radius: calc(24px * var(--squircle-scale));
    }
  }
</style>
