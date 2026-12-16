<script lang="ts">
  // The desktop's composer card: attached files, the input, and a bar with
  // the paperclip and Send. Files come by the picker, paste or drop.
  import { chatModel } from "@/features/chat/model";
  import { composerModel } from "@/features/composer/model";
  import { Icon } from "@/shared/components/icon";
  import { HarnessMark } from "@/shared/components/harness-mark";
  import { ProjectIcon } from "../project-icon";
  import { StagedFiles } from "../staged-files";

  const { view } = chatModel;
  const { staged, hint } = composerModel;

  let text = $state("");
  let sending = $state(false);
  let drop = $state(false);
  let area: HTMLTextAreaElement, picker: HTMLInputElement, form: HTMLFormElement;

  // How full the chat's context is, when its agent says.
  const used = $derived($view?.context?.tokens ?? 0);
  const size = $derived($view?.context?.window ?? 0);
  const fill = $derived($view?.context?.tokens != null && size > 0 ? used / size : null);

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
    {#if $view?.model}<span class="model">{#if $view.harness}<HarnessMark harness={$view.harness} />{/if}<span>{$view.model}</span></span>{/if}
    <button class="send" title="Send (Enter)" aria-label="Send" disabled={!can}><Icon name="send" /></button>
  </div>
</form>
<!-- The desktop composer's footer: where the chat works, and how full its context is. -->
<div class="footer">
  {#if $hint}
    <span class="hint">{$hint}</span>
  {:else}
    {#if $view?.project}<span class="label"><ProjectIcon name={$view.project} icon={$view.projectIcon} tone={$view.projectTone ?? 0} /><span>{$view.project}</span></span>{/if}
    {#if $view?.branch}<span class="label"><Icon name="branch" /><span>{$view.branch}</span></span>{/if}
  {/if}
  <span class="spacer"></span>
  {#if fill != null}
    <span class="context" class:warn={fill >= 0.75} class:full={fill >= 0.9} title="{used.toLocaleString()} of {size.toLocaleString()} tokens of context">
      <svg width="16" height="16" viewBox="0 0 16 16"><circle class="track" cx="8" cy="8" r="6" /><circle cx="8" cy="8" r="6" pathLength="100" stroke-dasharray="{Math.min(fill, 1) * 100} 100" /></svg>
      {Math.round(fill * 100)}%
    </span>
  {/if}
</div>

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
  .model {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    font-size: 12px;
    font-weight: 500;
    color: var(--faint);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .footer {
    position: relative;
    z-index: 1;
    display: flex;
    align-items: center;
    gap: 4px;
    height: 24px;
    margin: 6px 4px 0 10px;
    font-size: 12px;
    font-weight: 500;
    color: var(--faint);
    white-space: nowrap;
  }
  .hint,
  .label {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .label {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 0 8px 0 0;

    & span {
      overflow: hidden;
      text-overflow: ellipsis;
    }
  }
  /* The desktop's 16px ring: a faint track under the arc from twelve o'clock. */
  .context {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: 11px;
    font-weight: 400;
    color: var(--muted);

    & svg {
      transform: rotate(-90deg);
      fill: none;
      stroke: currentColor;
      stroke-width: 1.8;
    }
    & .track {
      stroke: var(--faint);
      opacity: 0.25;
    }
    &.warn {
      color: var(--warning);
    }
    &.full {
      color: var(--caution);
    }
  }
  @supports (corner-shape: squircle) {
    .composer {
      corner-shape: var(--squircle);
      border-radius: calc(24px * var(--squircle-scale));
    }
  }
</style>
