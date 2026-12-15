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

  const el = (tag, cls, text) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text != null) e.textContent = text;
    return e;
  };

  function message(m) {
    if (m.role === "user") {
      const row = el("div", "msg user");
      const b = el("div", "bubble");
      b.append(m.html != null ? prose(m.html) : el("div", "", m.text));
      row.append(b);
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
    if (m.text) row.append(m.html != null ? prose(m.html) : el("div", "prose", m.text));
    if (m.status === "streaming") row.append(el("p", "working", "Working"));
    else if (m.status === "aborted") row.append(el("div", "meta", "Stopped"));
    return row;
  }

  function request(r, name) {
    const row = el("div", "msg user pending");
    const b = el("div", "bubble");
    b.append(el("div", "", r.text));
    b.firstChild.style.whiteSpace = "pre-wrap";
    row.append(b, el("div", "meta", name + " · waiting for the host"));
    return row;
  }

  // Rows are kept by id while their content is the same, so an open tool
  // list or a text selection survives the next update.
  let rows = new Map();
  function render(view) {
    const main = document.querySelector("main");
    const atBottom = main.scrollHeight - main.scrollTop - main.clientHeight < 80;
    document.title = view.title + " · Commutator";
    $("title").textContent = view.title;
    const until = new Date(view.expiresAt).toLocaleString([], { hour: "2-digit", minute: "2-digit", weekday: "short" });
    $("status").textContent = "as " + view.guestName;
    $("hint").textContent = (view.autoSend ? "Your messages go straight to the agent"
      : "The host sees your message before the agent does") + " · link valid until " + until;
    const next = new Map(), children = [];
    const keep = (id, data, make) => {
      const key = JSON.stringify(data), old = rows.get(id);
      const row = old && old.key === key ? old.row : make();
      next.set(id, { key, row });
      children.push(row);
    };
    for (const m of view.messages) keep("m:" + m.id, m, () => message(m));
    for (const r of view.requests) keep("r:" + r.id, r, () => request(r, view.guestName));
    rows = next;
    note(view.messages.length || view.requests.length ? "" : "No messages yet.");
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

  const text = $("text"), sendButton = $("send").querySelector("button");
  const grow = () => {
    text.style.height = "auto";
    text.style.height = text.scrollHeight + "px";
    sendButton.disabled = !text.value.trim();
  };
  text.addEventListener("input", grow);
  $("send").addEventListener("submit", (event) => {
    event.preventDefault();
    const value = text.value.trim();
    const session = localStorage.getItem(key);
    if (!value || !session) return;
    sendButton.disabled = true;
    call("GuestSend", { session, text: value })
      .then(() => { text.value = ""; }, (error) => { $("hint").textContent = error.message; })
      .finally(grow);
  });
  text.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
      event.preventDefault();
      $("send").requestSubmit();
    }
  });

  if (!device || !secret) finish("This link is incomplete. Ask the host for a new one.");
  else connect();
})();
