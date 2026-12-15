// The link to the host's engine: JSON-RPC over the guest relay
// (`/g/{device}/ws`) and, once the host answers an offer (GuestRtc), over a
// WebRTC DataChannel straight to its computer, end to end encrypted. Calls go
// the direct way while it's open; the relay stays up for when it isn't.
import { atom } from "nanostores";

export const route = atom<"connecting" | "relay" | "direct">("connecting");
export const hostOffline = atom(false);

const ICE = [{ urls: ["stun:stun.l.google.com:19302", "stun:stun1.l.google.com:19302"] }];
// A text goes over the DataChannel as marked pieces: "+" more follow, "." the
// last (commutator_preview::guest). 8192 UTF-16 units is at most 24 KiB.
const PIECE = 8192;

type Way = WebSocket | RTCDataChannel;
type Call = { resolve: (v: any) => void; reject: (e: Error) => void; onItem?: (item: any) => void; via: Way };

let device = "", ws: WebSocket | null = null, dc: RTCDataChannel | null = null;
let nextId = 1, delay = 1000, ping = 0, stopped = false, trying = false, refused = false;
const calls = new Map<number, Call>();
let on = { open() {}, relay() {} };

export function start(id: string, handlers: typeof on) {
  device = id;
  on = handlers;
  connect();
}

export function stop() {
  stopped = true;
  ws?.close();
  dc?.close();
}

const isOpen = (via: Way) => via.readyState === "open" || via.readyState === WebSocket.OPEN;
const channel = (): Way | null => (dc && isOpen(dc) ? dc : ws && isOpen(ws) ? ws : null);
export const connected = () => !!channel();

function send(via: Way, text: string) {
  if (via !== dc) return via.send(text);
  let at = 0;
  do {
    let end = Math.min(at + PIECE, text.length);
    // Never between a surrogate pair's halves.
    if (end < text.length && /[\uD800-\uDBFF]/.test(text[end - 1])) end--;
    via.send((end < text.length ? "+" : ".") + text.slice(at, end));
    at = end;
  } while (at < text.length);
}

/** A call and its stream items; `cancel` stops a stream. */
export function stream<T = any>(method: string, params: object, onItem?: (item: T) => void) {
  const via = channel();
  const id = nextId++;
  const done = new Promise<any>((resolve, reject) => {
    if (!via) return reject(new Error("Not connected."));
    calls.set(id, { resolve, reject, onItem, via });
    send(via, JSON.stringify({ id, method, params }));
  });
  const cancel = () => {
    const c = calls.get(id);
    if (!c) return;
    calls.delete(id);
    if (isOpen(c.via)) send(c.via, JSON.stringify({ id, cancel: true }));
  };
  return { done, cancel };
}

export const call = <T = any>(method: string, params: object): Promise<T> => stream(method, params).done;

function onFrame(data: string) {
  let frame;
  try { frame = JSON.parse(data); } catch { return; } // "pong"
  if (frame.error && frame.id === undefined) return hostOffline.set(true);
  const c = calls.get(frame.id);
  if (!c) return;
  if ("item" in frame) return c.onItem?.(frame.item);
  calls.delete(frame.id);
  if (frame.err) c.reject(new Error(frame.err));
  else c.resolve("ok" in frame ? frame.ok : null);
}

// What was in flight on a way that went down fails, to be asked again.
function lost(via: Way) {
  for (const [id, c] of calls) if (c.via === via) { calls.delete(id); c.reject(new Error("Disconnected.")); }
}

function connect() {
  if (stopped) return;
  const socket = (ws = new WebSocket(location.origin.replace(/^http/, "ws") + "/g/" + encodeURIComponent(device) + "/ws"));
  socket.onopen = () => {
    delay = 1000;
    hostOffline.set(false);
    ping = setInterval(() => isOpen(socket) && socket.send("ping"), 25000);
    if (!dc) route.set("relay");
    on.open();
  };
  socket.onmessage = (event) => onFrame(event.data);
  socket.onclose = () => {
    clearInterval(ping);
    lost(socket);
    if (!dc) route.set("connecting");
    if (stopped) return;
    setTimeout(connect, delay);
    delay = Math.min(delay * 2, 30000);
  };
}

/** Tries the direct way; true once calls go over it. */
export async function goDirect(session: string) {
  if (trying || refused || dc || typeof RTCPeerConnection === "undefined") return false;
  trying = true;
  const pc = new RTCPeerConnection({ iceServers: ICE });
  const next = pc.createDataChannel("commutator-guest", { ordered: true });
  try {
    await pc.setLocalDescription(await pc.createOffer());
    await gathered(pc, 1500);
    const reply = await call<{ sdp: string }>("GuestRtc", { session, sdp: pc.localDescription!.sdp });
    await pc.setRemoteDescription({ type: "answer", sdp: reply.sdp });
    await opened(next, 10000);
  } catch (error) {
    pc.close();
    trying = false;
    // An engine from before direct links.
    if (/Not available/.test((error as Error).message)) refused = true;
    return false;
  }
  trying = false;
  dc = next;
  let text = "";
  next.onmessage = (event) => {
    text += event.data.slice(1);
    if (event.data[0] !== ".") return;
    const whole = text;
    text = "";
    onFrame(whole);
  };
  const close = () => {
    if (dc !== next) return;
    dc = null;
    pc.close();
    lost(next);
    route.set(ws && isOpen(ws) ? "relay" : "connecting");
    on.relay();
  };
  next.onclose = close;
  pc.onconnectionstatechange = () => ["failed", "closed", "disconnected"].includes(pc.connectionState) && close();
  route.set("direct");
  return true;
}

// The offer carries every candidate (nothing is trickled), so it waits for
// gathering, at most `ms`.
const gathered = (pc: RTCPeerConnection, ms: number) => new Promise<void>((resolve) => {
  if (pc.iceGatheringState === "complete") return resolve();
  const timer = setTimeout(resolve, ms);
  pc.onicegatheringstatechange = () => {
    if (pc.iceGatheringState === "complete") { clearTimeout(timer); resolve(); }
  };
});

const opened = (channel: RTCDataChannel, ms: number) => new Promise<void>((resolve, reject) => {
  const timer = setTimeout(() => reject(new Error("No direct connection.")), ms);
  channel.onopen = () => { clearTimeout(timer); resolve(); };
  channel.onclose = () => { clearTimeout(timer); reject(new Error("No direct connection.")); };
});
