// The guest link: `/g/{device}#{secret}`. The session the host gives this
// browser is kept in localStorage, so the link stays this browser's.
export const device = decodeURIComponent(location.pathname.split("/")[2] || "");

// Signing in leaves the page and comes back without the fragment (it never
// reaches the server): the secret waits in this tab's sessionStorage.
const away = "commutator-guest:away";
if (!location.hash && sessionStorage.getItem(away)) history.replaceState(null, "", "#" + sessionStorage.getItem(away));
sessionStorage.removeItem(away);
export const secret = location.hash.slice(1);

/** The server's sign-in, coming back to this link. */
export function signInUrl(provider: "google" | "apple") {
  sessionStorage.setItem(away, secret);
  return `/auth/web?provider=${provider}&back=${encodeURIComponent(location.pathname)}`;
}

/** Who this browser is signed in to the server as, if anyone. */
export type Me = { name: string | null; picture: string | null };
export const me: Promise<Me | null> = fetch("/web/me", { credentials: "same-origin" })
  .then((r) => (r.status === 200 ? r.json() : null))
  .catch(() => null);

const key = "commutator-guest:" + secret;
export const session = () => localStorage.getItem(key) ?? "";
export const keepSession = (value: string) => localStorage.setItem(key, value);
export const forgetSession = () => localStorage.removeItem(key);
