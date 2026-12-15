// What the guest writes: the attached files, which upload as they're added
// (GuestUpload in chunks, then GuestCommit) and go with the next Send, and
// their messages waiting for the host.
import { atom } from "nanostores";
import * as net from "@/shared/api/net";
import { session } from "@/shared/api/link";

export type Staged = { id: string; file: File; url: string | null; state: "uploading" | "done" | "failed"; progress: number };

export const staged = atom<Staged[]>([]);
export const hint = atom("");

const MAX_FILE = 20 * 1024 * 1024, CHUNK = 33000;

const patch = (id: string, change: Partial<Staged>) =>
  staged.set(staged.get().map((f) => (f.id === id ? { ...f, ...change } : f)));
const isStaged = (id: string) => staged.get().some((f) => f.id === id);
const toBase64 = (bytes: Uint8Array) => {
  let out = "";
  for (let i = 0; i < bytes.length; i += 0x8000) out += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(out);
};

async function upload(f: Staged) {
  const bytes = new Uint8Array(await f.file.arrayBuffer());
  for (let seq = 0, at = 0; at < bytes.length || seq === 0; seq++, at += CHUNK) {
    if (!isStaged(f.id)) return;
    await net.call("GuestUpload", { session: session(), upload: f.id, seq, data: toBase64(bytes.subarray(at, at + CHUNK)) });
    patch(f.id, { progress: Math.min(100, Math.round(((at + CHUNK) / bytes.length) * 100)) });
  }
  await net.call("GuestCommit", { session: session(), upload: f.id, name: f.file.name || "file" });
}

export function stage(file: File) {
  if (file.size > MAX_FILE) return hint.set(file.name + " is over 20 MB.");
  if (staged.get().length >= 10) return hint.set("10 files at most.");
  const f: Staged = {
    id: Math.random().toString(36).slice(2, 12) + Date.now().toString(36),
    file,
    url: file.type.startsWith("image/") ? URL.createObjectURL(file) : null,
    state: "uploading",
    progress: 0,
  };
  staged.set([...staged.get(), f]);
  upload(f).then(
    () => patch(f.id, { state: "done" }),
    (error: Error) => {
      patch(f.id, { state: "failed" });
      hint.set(file.name + ": " + error.message);
    },
  );
}

export function unstage(id: string) {
  const f = staged.get().find((g) => g.id === id);
  if (f?.url) URL.revokeObjectURL(f.url);
  staged.set(staged.get().filter((g) => g.id !== id));
}

/** Sends the text and the attached files; true when it went. */
export async function send(text: string) {
  const files = staged.get();
  if ((!text && !files.length) || files.some((f) => f.state !== "done") || !session()) return false;
  try {
    await net.call("GuestSend", { session: session(), text, attachments: files.map((f) => f.id) });
  } catch (error) {
    hint.set((error as Error).message);
    return false;
  }
  for (const f of files) if (f.url) URL.revokeObjectURL(f.url);
  staged.set([]);
  hint.set("");
  return true;
}

/** Takes back a message the host hasn't let through. */
export const cancelRequest = (id: string) =>
  net.call("GuestCancel", { session: session(), id }).catch((error: Error) => hint.set(error.message));
