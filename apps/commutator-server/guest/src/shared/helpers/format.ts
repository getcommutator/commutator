/** A turn's time as the desktop shows it (format_elapsed). */
export const elapsed = (s: number) =>
  s < 60 ? s + "s"
    : s < 3600 ? Math.floor(s / 60) + "m " + (s % 60) + "s"
    : s < 86400 ? Math.floor(s / 3600) + "h " + Math.floor((s % 3600) / 60) + "m"
    : Math.floor(s / 86400) + "d " + Math.floor((s % 86400) / 3600) + "h";

export const count = (n: number, one: string, many: string) => (n === 1 ? "1 " + one : n + " " + many);

export const oneLine = (text: string) => text.split(/\s+/).join(" ");
