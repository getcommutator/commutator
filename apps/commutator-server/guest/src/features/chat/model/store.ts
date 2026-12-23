// The chat as the host shows it (GuestWatch), and which screen the page is on.
import { atom } from "nanostores";
import * as net from "@/shared/api/net";
import { device, secret, session, keepSession, forgetSession } from "@/shared/api/link";
import type { Message, View } from "@/shared/api/types";

export const phase = atom<"connecting" | "join" | "chat" | "paused" | "ended">("connecting");
export const note = atom("Connecting…");
export const view = atom<View | null>(null);
export const { route, hostOffline } = net;

// How many of the latest messages the view holds; scrolling up asks for more.
const STEP = 100, MAX = 600;
let limit = 60;
let watching: ReturnType<typeof net.stream> | null = null;

const later = (fn: () => void) => setTimeout(() => net.connected() && fn(), 10000);

function finish(text: string) {
  phase.set("ended");
  view.set(null);
  note.set(text);
  net.stop();
}

function begin() {
  if (!session()) {
    note.set("");
    phase.set("join");
    return;
  }
  watch();
  net.goDirect(session()).then((direct) => direct && watch());
}

function failed(error: Error) {
  const text = error.message || String(error);
  if (/ended|another browser/.test(text)) {
    forgetSession();
    return finish(text);
  }
  note.set(text);
  later(begin); // paused or busy
}

// One watch at a time, on the best way to the host: a new one replaces it.
function watch() {
  watching?.cancel();
  const w = net.stream<View>("GuestWatch", { session: session(), limit }, (next) => {
    if (watching !== w) return;
    const prev = view.get();
    const whole = next.reset || next.remove === undefined || !prev;
    next.messages = whole ? next.messages : merge(prev.messages, next);
    view.set(next);
    phase.set("chat");
    note.set(next.messages.length ? "" : "No messages yet.");
  });
  watching = w;
  w.done.then(
    () => {
      if (watching !== w) return;
      phase.set("paused"); // the link stopped or paused
      note.set("The host stopped or paused sharing. Checking again…");
      later(begin);
    },
    // A way that went down: the next one watches again.
    (error: Error) => watching === w && !/^(Dis|Not )connected\.$/.test(error.message) && failed(error),
  );
}

// A change into the messages the page has. Unchanged ones stay the same
// objects, so their rows don't render again.
function merge(old: Message[], change: View): Message[] {
  const gone = new Set(change.remove);
  const changed = new Map(change.messages.map((m) => [m.id, m]));
  const out = old.filter((m) => !gone.has(m.id)).map((m) => changed.get(m.id) ?? m);
  const have = new Set(out.map((m) => m.id));
  for (const m of change.messages) if (!have.has(m.id)) out.push(m);
  if (!change.order) return out;
  const byId = new Map(out.map((m) => [m.id, m]));
  return change.order.flatMap((id) => byId.get(id) ?? []);
}

export function loadOlder() {
  if (!view.get()?.older || limit >= MAX || !watching) return;
  limit = Math.min(limit + STEP, MAX);
  watch();
}

// While the host answers a join. The link is spent by the first one to reach
// it, so a second press would only be told it's taken.
export const joining = atom(false);

// `asAccount`: as the account this browser is signed in to, which the
// server tells the host (name and photo) instead of `name`.
export function join(name: string, asAccount = false) {
  if (joining.get()) return;
  if (session()) return begin(); // joined in another tab meanwhile
  joining.set(true);
  net.call<{ session: string }>("GuestJoin", { secret, name, asAccount }).then((reply) => {
    keepSession(reply.session);
    begin();
  }, (error: Error) => {
    // Another tab of this browser has the link: its session is this one's too.
    if (session()) begin();
    else failed(error);
  }).finally(() => joining.set(false));
}

// A chat's pictures, read from the host in chunks (GuestImage) and kept as
// blob URLs by key, so a redraw doesn't fetch them again.
type Chunk = { data: string; mimeType: string; done: boolean; nextOffset: number };
const pictures = new Map<string, Promise<string>>();
export function picture(image: string) {
  if (!pictures.has(image)) {
    pictures.set(image, (async () => {
      const parts: Uint8Array[] = [];
      let offset = 0, type = "";
      for (;;) {
        const chunk = await net.call<Chunk>("GuestImage", { session: session(), image, offset });
        parts.push(Uint8Array.from(atob(chunk.data), (c) => c.charCodeAt(0)));
        type = chunk.mimeType;
        if (chunk.done) break;
        offset = chunk.nextOffset;
      }
      return URL.createObjectURL(new Blob(parts as BlobPart[], { type }));
    })().catch((error) => { pictures.delete(image); throw error; }));
  }
  return pictures.get(image)!;
}

if (!device || !secret) finish("This link is incomplete. Ask the host for a new one.");
else net.start(device, {
  open: begin,
  // Back on the relay: watch there, and try the direct way again later.
  relay: () => {
    watch();
    setTimeout(() => net.goDirect(session()).then((direct) => direct && watch()), 15000);
  },
});
