// A guest link's page: `/g/{device}#{secret}`. Speaks JSON-RPC over
// `/g/{device}/ws` to the host's engine (GuestJoin, GuestWatch, GuestSend).
// The secret stays in the fragment; the session the host gives this browser
// is kept in localStorage, so the link stays this browser's.
(() => {
  const $ = (id) => document.getElementById(id);
  const device = decodeURIComponent(location.pathname.split("/")[2] || "");
  const secret = location.hash.slice(1);
  const key = "commutator-guest:" + secret;
  let ws = null, nextId = 1, calls = new Map(), ended = false, delay = 1000, ping = null;

  const note = (text) => { $("note").textContent = text; $("note").hidden = !text; };
  const finish = (text) => {
    ended = true;
    $("join").hidden = $("footer").hidden = true;
    $("log").replaceChildren();
    note(text);
    if (ws) ws.close();
  };

  function call(method, params, onItem) {
    return new Promise((resolve, reject) => {
      if (!ws || ws.readyState !== WebSocket.OPEN) return reject(new Error("Not connected."));
      const id = nextId++;
      calls.set(id, { resolve, reject, onItem });
      ws.send(JSON.stringify({ id, method, params }));
    });
  }

  function onFrame(data) {
    let frame;
    try { frame = JSON.parse(data); } catch { return; } // "pong"
    if (frame.error && frame.id === undefined) {
      $("status").textContent = "Host offline";
      note("The host's computer is offline. Retrying…");
      return;
    }
    const c = calls.get(frame.id);
    if (!c) return;
    if ("item" in frame) return c.onItem && c.onItem(frame.item);
    calls.delete(frame.id);
    if (frame.err) c.reject(new Error(frame.err));
    else c.resolve("ok" in frame ? frame.ok : null);
  }

  function connect() {
    if (ended) return;
    const url = location.origin.replace(/^http/, "ws") + "/g/" + encodeURIComponent(device) + "/ws";
    ws = new WebSocket(url);
    ws.onopen = () => {
      delay = 1000;
      ping = setInterval(() => ws.readyState === WebSocket.OPEN && ws.send("ping"), 25000);
      start();
    };
    ws.onmessage = (event) => onFrame(event.data);
    ws.onclose = () => {
      clearInterval(ping);
      for (const c of calls.values()) c.reject(new Error("Disconnected."));
      calls.clear();
      if (ended) return;
      setTimeout(connect, delay);
      delay = Math.min(delay * 2, 30000);
    };
  }

  function start() {
    const session = localStorage.getItem(key);
    if (session) return watch(session);
    note("");
    $("join").hidden = false;
    $("name").focus();
  }

  function failed(error) {
    const text = error.message || String(error);
    if (/ended|another browser/.test(text)) {
      localStorage.removeItem(key);
      return finish(text);
    }
    note(text);
    // Paused or busy: look again later.
    setTimeout(() => ws && ws.readyState === WebSocket.OPEN && start(), 10000);
  }

  function watch(session) {
    $("join").hidden = true;
    call("GuestWatch", { session }, render).then(
      () => { // the stream ended: the link stopped or paused
        $("footer").hidden = true;
        note("The host stopped or paused sharing. Checking again…");
        setTimeout(() => ws && ws.readyState === WebSocket.OPEN && start(), 10000);
      },
      failed,
    );
  }

  // Simple highlighting in the theme's colours: comments, strings, numbers,
  // keywords, calls, types and properties. ponytail: one regex for every
  // language; a real grammar when guests read code that this gets wrong.
  const KEYWORDS = new Set(("as async await break case catch class const continue crate def default defer del do dyn elif else " +
    "end enum esac except export extends extern false fi final finally fn for from func function go if impl import in " +
    "instanceof interface is lambda let loop match mod move mut new nil none not null of or and package pass private " +
    "protected pub public raise ref return self Self static struct super switch then this throw trait true True False None try " +
    "type typeof undefined unsafe use val var void where while with yield").split(" "));
  const TYPES = new Set(("any bool boolean char f32 f64 float i8 i16 i32 i64 i128 int isize never number object str " +
    "string u8 u16 u32 u64 u128 unknown usize").split(" "));
  const HASH_COMMENTS = /^(sh|bash|zsh|shell|console|py|python|rb|ruby|ya?ml|toml|dockerfile|make|makefile|r|perl|nix|conf|ini)$/i;
  const esc = (t) => t.replace(/[&<>]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;" })[c]);
  function highlight(code, lang) {
    const comment = HASH_COMMENTS.test(lang) ? "#[^\\n]*" : /^(sql|lua|hs|haskell)$/i.test(lang) ? "--[^\\n]*"
      : "\\/\\/[^\\n]*|\\/\\*[\\s\\S]*?\\*\\/";
    const re = new RegExp("(" + comment + ")|(\"(?:\\\\.|[^\"\\\\\\n])*\"|'(?:\\\\.|[^'\\\\\\n])*'|`(?:\\\\.|[^`\\\\])*`)" +
      "|(\\b\\d[\\w.]*)|([A-Za-z_$][\\w$]*)", "g");
    let out = "", last = 0, m;
    while ((m = re.exec(code))) {
      out += esc(code.slice(last, m.index));
      last = re.lastIndex;
      let cls = m[1] ? "c" : m[2] ? "s" : m[3] ? "n" : "";
      if (m[4]) {
        const word = m[4], before = code[m.index - 1], after = code.slice(last).match(/^\s*(\(|!\()/);
        cls = KEYWORDS.has(word) ? "k" : after ? "f" : before === "." ? "p" : TYPES.has(word) || /^[A-Z]/.test(word) ? "t" : "";
      }
      out += cls ? '<span class="' + cls + '">' + esc(m[0]) + "</span>" : esc(m[0]);
    }
    return out + esc(code.slice(last));
  }

  // The host renders markdown to escaped HTML (guest_links::message_html);
  // the CSP runs no script but /guest.js. Code blocks get their card here.
  function prose(html) {
    const el = document.createElement("div");
    el.className = "prose";
    el.innerHTML = html;
    for (const pre of el.querySelectorAll("pre[data-lang]")) {
      const code = pre.textContent, lang = pre.dataset.lang;
      pre.firstChild.innerHTML = highlight(code, lang);
      const card = document.createElement("div");
      card.className = "code";
      const head = document.createElement("div");
      head.className = "code-head";
      const label = document.createElement("span");
      label.textContent = lang;
      const copy = document.createElement("button");
      copy.type = "button";
      copy.textContent = "Copy";
      copy.onclick = () => navigator.clipboard.writeText(code).then(() => {
        copy.textContent = "Copied";
        setTimeout(() => { copy.textContent = "Copy"; }, 1500);
      });
      head.append(label, copy);
      pre.replaceWith(card);
      card.append(head, pre);
    }
    return el;
  }

  // A chat's pictures, read from the host in chunks (GuestImage) and kept
  // as blob URLs by key, so a redraw doesn't fetch them again.
  const pictures = new Map();
  function picture(image) {
    if (!pictures.has(image)) {
      const session = localStorage.getItem(key);
      pictures.set(image, (async () => {
        const parts = [];
        let offset = 0, type = "";
        for (;;) {
          const chunk = await call("GuestImage", { session, image, offset });
          parts.push(Uint8Array.from(atob(chunk.data), (c) => c.charCodeAt(0)));
          type = chunk.mimeType;
          if (chunk.done) break;
          offset = chunk.nextOffset;
        }
        return URL.createObjectURL(new Blob(parts, { type }));
      })().catch((error) => { pictures.delete(image); throw error; }));
    }
    return pictures.get(image);
  }

  function shots(images) {
    const box = el("div", "shots");
    for (const image of images) {
      const slot = el("div", "loading", image.name);
      box.append(slot);
      picture(image.key).then((url) => {
        const link = el("a");
        link.href = url;
        link.target = "_blank";
        const img = el("img");
        img.src = url;
        img.alt = image.name;
        link.append(img);
        slot.replaceWith(link);
      }, () => { slot.textContent = image.name + " (couldn't load)"; });
    }
    return box;
  }

  const el = (tag, cls, text) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text != null) e.textContent = text;
    return e;
  };

  function message(m) {
    if (m.role === "user") {
      const row = el("div", "msg user");
      if (m.images && m.images.length) row.append(shots(m.images));
      const b = el("div", "bubble");
      const body = m.html != null ? prose(m.html) : el("div", "", m.text);
      // A guest's message: their name as a badge on the bubble's corner, as
      // the host's app shows it.
      if (m.guest) {
        const chip = el("span", "chip");
        chip.innerHTML = USER_ICON;
        chip.append(m.guest);
        b.classList.add("guest");
        b.append(chip);
      }
      if (m.text || m.guest) b.append(body);
      if (b.childNodes.length) row.append(b);
      return row;
    }
    const row = el("div", "msg agent");
    if (m.tools && m.tools.length) {
      const d = el("details", "tools");
      d.append(el("summary", "", m.tools.length === 1 ? "1 tool call" : m.tools.length + " tool calls"));
      const list = el("ol");
      for (const t of m.tools) list.append(el("li", "", t));
      d.append(list);
      row.append(d);
    }
    if (m.images && m.images.length) row.append(shots(m.images));
    if (m.text) row.append(m.html != null ? prose(m.html) : el("div", "prose", m.text));
    if (m.status === "aborted") row.append(el("div", "meta", "Stopped"));
    return row;
  }

  // The desktop's working trailer (transcript.rs render_working_trailer):
  // the 3×3 gradient spinner, a flavour word that turns every 7 seconds and
  // the turn's timer, both rolling as they change (roll_text.rs).
  const WORDS = ["Commutatoring", "Thinking", "Pondering", "Scheming", "Brewing", "Weaving", "Tinkering",
    "Musing", "Composing", "Sifting", "Untangling", "Distilling", "Sketching", "Plotting", "Riffing",
    "Combobulating", "Percolating", "Marinating", "Noodling", "Puzzling", "Conjuring"];
  const TINTS = ["#B6D3EF", "#EDB185", "#F888A0"];
  const ROLL_MS = 550;
  const elapsed = (s) => s < 60 ? s + "s" : s < 3600 ? Math.floor(s / 60) + "m " + (s % 60) + "s"
    : s < 86400 ? Math.floor(s / 3600) + "h " + Math.floor((s % 3600) / 60) + "m"
    : Math.floor(s / 86400) + "d " + Math.floor((s % 86400) / 3600) + "h";
  // A label whose changed middle rolls: old glyphs rise out as new ones rise
  // in, staggered left to right; the ends it shares with the old value stay.
  function roller(cls) {
    const e = el("span", cls);
    let cur = null, settle = 0;
    return {
      el: e,
      reset() { cur = null; },
      set(text) {
        if (text === cur) return;
        const old = cur;
        cur = text;
        if (old == null || matchMedia("(prefers-reduced-motion: reduce)").matches) { e.textContent = text; return; }
        let p = 0;
        while (p < old.length && p < text.length && old[p] === text[p]) p++;
        let s = 0;
        while (s < old.length - p && s < text.length - p && old[old.length - 1 - s] === text[text.length - 1 - s]) s++;
        const incoming = text.slice(p, text.length - s), outgoing = old.slice(p, old.length - s);
        const n = Math.max(incoming.length, outgoing.length, 1);
        const glyphs = (str, dir) => [...str].map((ch, i) => {
          const g = el("span", "g " + dir, ch);
          g.style.animationDelay = Math.round((i / n) * 0.3 * ROLL_MS) + "ms";
          return g;
        });
        const mid = el("span", "roll"), into = el("span"), out = el("span", "out");
        into.append(...glyphs(incoming, "rise-in"));
        out.append(...glyphs(outgoing, "rise-out"));
        mid.append(into, out);
        e.replaceChildren(text.slice(0, p), mid, text.slice(text.length - s));
        clearTimeout(settle);
        settle = setTimeout(() => { if (cur === text) e.textContent = text; }, ROLL_MS * 1.3 + 50);
      },
    };
  }
  const working = (() => {
    const w = el("div", "working");
    const spin = el("span", "gspin");
    for (let r = 0; r < 3; r++) for (let c = 0; c < 3; c++) {
      const cell = el("i");
      cell.style.background = TINTS[r];
      // The wave rises from the bottom row (gspin_cell_phase).
      cell.style.animationDelay = -Math.round(((2 - r + Math.abs(c - 1)) / 4) * 750) + "ms";
      spin.append(cell);
    }
    const word = roller("word"), timer = roller("timer");
    w.append(spin, word.el, timer.el);
    let since = null, seed = 0, tick = 0;
    const update = () => {
      const secs = Math.max(0, Math.floor((Date.now() - since) / 1000));
      word.set(WORDS[(seed + Math.floor(secs / 7)) % WORDS.length] + "…");
      timer.set(elapsed(secs));
    };
    return {
      el: w,
      start(at, flavour) {
        if (at !== since || flavour !== seed) { since = at; seed = flavour; word.reset(); timer.reset(); }
        update();
        if (!tick) tick = setInterval(update, 1000);
      },
      stop() { clearInterval(tick); tick = 0; since = null; },
    };
  })();

  const USER_ICON = '<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="8" r="4"/><path d="M4 21a8 8 0 0 1 16 0"/></svg>';
  // A drawn cross: a text × sits off-centre in its circle by the font's metrics.
  const CLOSE_ICON = '<svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M2.5 2.5l5 5M7.5 2.5l-5 5"/></svg>';
  const CLOCK_ICON = '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/></svg>';
  const TRASH_ICON = '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 7h16M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3"/></svg>';

  // The guest's messages the host hasn't sent: one line each, like the
  // desktop's queue, in a tray above the composer.
  const count = (n) => (n === 1 ? "1 message" : n + " messages");
  function head(icon, title, n) {
    const h = el("div", "tray-head");
    h.innerHTML = icon;
    const label = el("span");
    label.append(el("b", "", title), " · " + count(n));
    h.append(label);
    return h;
  }
  function line(text, files) {
    const l = el("span", "line", text.split(/\s+/).join(" "));
    if (files) l.append(el("span", "files", (text ? " · " : "") + files));
    return l;
  }
  // The tray: the guest's own messages the host hasn't let through yet (they
  // can take one back), then the chat's queue, waiting for the agent.
  function queue(requests, queued) {
    $("queue").hidden = !requests.length && !queued.length;
    const rows = [];
    if (requests.length) {
      rows.push(head(USER_ICON, "Waiting for the host", requests.length));
      for (const r of requests) {
        const row = el("div", "tray-row");
        row.title = r.text;
        const remove = el("button", "icon-btn");
        remove.type = "button";
        remove.title = "Take back";
        remove.setAttribute("aria-label", "Take back");
        remove.innerHTML = TRASH_ICON;
        remove.onclick = () => call("GuestCancel", { session: localStorage.getItem(key), id: r.id }).catch((e) => { $("hint").textContent = e.message; });
        row.append(line(r.text, (r.attachments || []).join(", ")), remove);
        rows.push(row);
      }
    }
    if (queued.length) {
      rows.push(head(CLOCK_ICON, "Queued", queued.length));
      for (const q of queued) {
        const row = el("div", "tray-row");
        row.title = q.text;
        const l = line(q.text, q.files ? (q.files === 1 ? "1 file" : q.files + " files") : "");
        if (q.guest) l.prepend(el("span", "files", q.guest + ": "));
        row.append(l);
        rows.push(row);
      }
    }
    $("queue-rows").replaceChildren(...rows);
  }

  // Rows are kept by id while their content is the same, so an open tool
  // list or a text selection survives the next update.
  let rows = new Map();
  function render(view) {
    const main = document.querySelector("main");
    const atBottom = main.scrollHeight - main.scrollTop - main.clientHeight < 80;
    document.title = view.title + " · Commutator";
    $("title").textContent = view.title;
    // ponytail: time only; a link lasts at most 24 hours.
    const until = new Date(view.expiresAt).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
    $("status").textContent = "as " + view.guestName + " · until " + until;
    $("hint").textContent = view.autoSend ? "Goes straight to the agent" : "The host reads it first";
    const next = new Map(), children = [];
    const keep = (id, data, make) => {
      const key = JSON.stringify(data), old = rows.get(id);
      const row = old && old.key === key ? old.row : make();
      next.set(id, { key, row });
      children.push(row);
    };
    for (const m of view.messages) keep("m:" + m.id, m, () => message(m));
    rows = next;
    // The desktop's working line under the live reply: one element, right
    // after the log and never re-inserted, so its spinner and rolls run on.
    const live = view.messages.findIndex((m) => m.status === "streaming");
    if (live >= 0) {
      const asked = view.messages.slice(0, live).reverse().find((m) => m.role === "user");
      working.start((asked || view.messages[live]).at, view.flavour || 0);
      if (!working.el.isConnected) $("log").after(working.el);
    } else {
      working.stop();
      working.el.remove();
    }
    queue(view.requests, view.queue || []);
    note(view.messages.length ? "" : "No messages yet.");
    $("log").replaceChildren(...children);
    $("footer").hidden = false;
    if (atBottom) main.scrollTop = main.scrollHeight;
  }

  $("join").addEventListener("submit", (event) => {
    event.preventDefault();
    call("GuestJoin", { secret, name: $("name").value }).then((reply) => {
      localStorage.setItem(key, reply.session);
      watch(reply.session);
    }, failed);
  });

  // Attached files: each uploads to the host as it's added (GuestUpload in
  // chunks, then GuestCommit) and goes with the next Send.
  const MAX_FILE = 20 * 1024 * 1024, CHUNK = 33000;
  const text = $("text"), sendButton = $("send-button");
  let files = [];
  const ready = () => files.every((f) => f.state === "done");
  const refresh = () => {
    text.style.height = "auto";
    text.style.height = text.scrollHeight + "px";
    sendButton.disabled = !(text.value.trim() || files.length) || !ready();
  };
  const toBase64 = (bytes) => {
    let out = "";
    for (let i = 0; i < bytes.length; i += 0x8000) out += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
    return btoa(out);
  };
  async function upload(f) {
    const session = localStorage.getItem(key);
    const bytes = new Uint8Array(await f.file.arrayBuffer());
    for (let seq = 0, at = 0; at < bytes.length || seq === 0; seq++, at += CHUNK) {
      if (f.removed) return;
      await call("GuestUpload", { session, upload: f.id, seq, data: toBase64(bytes.subarray(at, at + CHUNK)) });
      f.tile.style.setProperty("--p", Math.min(100, Math.round(((at + CHUNK) / bytes.length) * 100)) + "%");
    }
    await call("GuestCommit", { session, upload: f.id, name: f.file.name || "file" });
  }
  function stage(file) {
    if (file.size > MAX_FILE) { $("hint").textContent = file.name + " is over 20 MB."; return; }
    if (files.length >= 10) { $("hint").textContent = "10 files at most."; return; }
    const f = { id: Math.random().toString(36).slice(2, 12) + Date.now().toString(36), file, state: "uploading" };
    f.tile = el("div", "tile uploading");
    if (file.type.startsWith("image/")) {
      const img = el("img");
      img.src = URL.createObjectURL(file);
      img.alt = file.name;
      f.tile.append(img);
    } else {
      f.tile.append(el("span", "name", file.name));
    }
    f.tile.title = file.name;
    const x = el("button", "x");
    x.innerHTML = CLOSE_ICON;
    x.type = "button";
    x.setAttribute("aria-label", "Remove " + file.name);
    x.onclick = () => { f.removed = true; files = files.filter((g) => g !== f); f.tile.remove(); $("staged").hidden = !files.length; refresh(); };
    f.tile.append(x);
    files.push(f);
    $("staged").append(f.tile);
    $("staged").hidden = false;
    refresh();
    upload(f).then(() => { f.state = "done"; f.tile.classList.remove("uploading"); refresh(); },
      (error) => { f.state = "failed"; f.tile.classList.replace("uploading", "failed"); $("hint").textContent = file.name + ": " + error.message; refresh(); });
  }
  const clearFiles = () => { files = []; $("staged").replaceChildren(); $("staged").hidden = true; };

  text.addEventListener("input", refresh);
  $("attach").onclick = () => $("picker").click();
  $("picker").onchange = () => { [...$("picker").files].forEach(stage); $("picker").value = ""; };
  text.addEventListener("paste", (event) => {
    const pasted = [...(event.clipboardData?.files || [])];
    if (pasted.length) { event.preventDefault(); pasted.forEach(stage); }
  });
  const composer = $("send");
  composer.addEventListener("dragover", (event) => { event.preventDefault(); composer.classList.add("drop"); });
  composer.addEventListener("dragleave", () => composer.classList.remove("drop"));
  composer.addEventListener("drop", (event) => {
    event.preventDefault();
    composer.classList.remove("drop");
    [...event.dataTransfer.files].forEach(stage);
  });
  composer.addEventListener("submit", (event) => {
    event.preventDefault();
    const value = text.value.trim();
    const session = localStorage.getItem(key);
    if ((!value && !files.length) || !ready() || !session) return;
    sendButton.disabled = true;
    call("GuestSend", { session, text: value, attachments: files.map((f) => f.id) })
      .then(() => { text.value = ""; clearFiles(); }, (error) => { $("hint").textContent = error.message; })
      .finally(refresh);
  });
  text.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
      event.preventDefault();
      composer.requestSubmit();
    }
  });

  if (!device || !secret) finish("This link is incomplete. Ask the host for a new one.");
  else connect();
})();
