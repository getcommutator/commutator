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

export type Request = { id: string; text: string; attachments: string[] };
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
