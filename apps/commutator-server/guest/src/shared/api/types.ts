// What the host's engine sends a guest (guest_links::guest_view).

export type Image = { key: string; name: string };

export type Message = {
  id: string;
  role: "user" | "assistant";
  text: string;
  html: string | null;
  guest: string | null;
  tools: string[];
  images: Image[];
  status: "streaming" | "aborted" | null;
  at: number;
};

/** `name`/`mine` are missing from older engines, which send only the guest's own. */
export type Request = { id: string; text: string; attachments: string[]; name?: string; mine?: boolean };
export type Queued = { id: string; text: string; guest: string | null; files: number };

export type View = {
  title: string;
  guestName: string;
  expiresAt: number;
  autoSend: boolean;
  flavour: number;
  messages: Message[];
  requests: Request[];
  queue?: Queued[];
  /** Under the composer, as the host's own shows them. Older engines send none. */
  project?: string | null;
  /** The project's artwork, read as a picture by this key; else a monogram in `projectTone`. */
  projectIcon?: string | null;
  projectTone?: number;
  branch?: string | null;
  model?: string | null;
  /** The harness's slug (`claude-code`, `codex`…): its mark beside the model. */
  harness?: string | null;
  context?: { tokens: number | null; window: number | null } | null;
  /** The window leaves out older messages. */
  older?: boolean;
  /** The first view of a watch: `messages` is all of them. After it,
   *  `messages` is what's new or changed, `remove` what left, and `order`
   *  comes when it isn't the page's own with the new ones at the end. An
   *  engine from before sends neither: each view is whole. */
  reset?: boolean;
  remove?: string[];
  order?: string[];
};
