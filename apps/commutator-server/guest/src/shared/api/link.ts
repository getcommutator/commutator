// The guest link: `/g/{device}#{secret}`. The session the host gives this
// browser is kept in localStorage, so the link stays this browser's.
export const device = decodeURIComponent(location.pathname.split("/")[2] || "");
export const secret = location.hash.slice(1);

const key = "commutator-guest:" + secret;
export const session = () => localStorage.getItem(key) ?? "";
export const keepSession = (value: string) => localStorage.setItem(key, value);
export const forgetSession = () => localStorage.removeItem(key);
