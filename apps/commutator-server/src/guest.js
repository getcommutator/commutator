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
    $("join").hidden = $("send").hidden = true;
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
    note("Enter your name to join the chat.");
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
        $("send").hidden = true;
        note("The host stopped or paused sharing. Checking again…");
        setTimeout(() => ws && ws.readyState === WebSocket.OPEN && start(), 10000);
      },
      failed,
    );
  }

  function bubble(cls, who, text, tools) {
    const el = document.createElement("div");
    el.className = "msg " + cls;
    const w = document.createElement("div");
    w.className = "who";
    w.textContent = who;
    el.append(w);
    if (text) {
      const t = document.createElement("div");
      t.className = "text";
      t.textContent = text;
      el.append(t);
    }
    if (tools && tools.length) {
      const t = document.createElement("div");
      t.className = "tools";
      t.textContent = tools.join("\n");
      el.append(t);
    }
    return el;
  }

  function render(view) {
    const main = document.querySelector("main");
    const atBottom = main.scrollHeight - main.scrollTop - main.clientHeight < 80;
    document.title = view.title + " · Commutator";
    $("title").textContent = view.title;
    const until = new Date(view.expiresAt).toLocaleString([], { hour: "2-digit", minute: "2-digit", weekday: "short" });
    $("status").textContent = "as " + view.guestName + " · until " + until;
    const rows = view.messages.map((m) =>
      bubble(m.role === "user" ? "user" : "agent", m.role === "user" ? "Host" : "Agent", m.text, m.tools));
    for (const r of view.requests) rows.push(bubble("user pending", view.guestName + " · waiting for the host", r.text));
    note(view.messages.length ? "" : "No messages yet.");
    $("log").replaceChildren(...rows);
    $("send").hidden = false;
    if (atBottom) main.scrollTop = main.scrollHeight;
  }

  $("join").addEventListener("submit", (event) => {
    event.preventDefault();
    call("GuestJoin", { secret, name: $("name").value }).then((reply) => {
      localStorage.setItem(key, reply.session);
      watch(reply.session);
    }, failed);
  });

  $("send").addEventListener("submit", (event) => {
    event.preventDefault();
    const text = $("text").value.trim();
    const session = localStorage.getItem(key);
    if (!text || !session) return;
    $("send").querySelector("button").disabled = true;
    call("GuestSend", { session, text })
      .then(() => { $("text").value = ""; }, (error) => { $("status").textContent = error.message; })
      .finally(() => { $("send").querySelector("button").disabled = false; });
  });
  $("text").addEventListener("keydown", (event) => {
    if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) $("send").requestSubmit();
  });

  if (!device || !secret) finish("This link is incomplete. Ask the host for a new one.");
  else connect();
})();
