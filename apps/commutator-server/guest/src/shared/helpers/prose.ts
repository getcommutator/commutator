// The host renders markdown to escaped HTML (guest_links::message_html); the
// CSP runs no script but the page's own. Code blocks get their card here.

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
const esc = (t: string) => t.replace(/[&<>]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;" })[c]!);

export function highlight(code: string, lang: string) {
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

/** Svelte action: the host's HTML, its code blocks as cards with Copy. */
export function prose(node: HTMLElement, html: string) {
  const render = (html: string) => {
    node.innerHTML = html;
    for (const pre of node.querySelectorAll<HTMLElement>("pre[data-lang]")) {
      const code = pre.textContent ?? "", lang = pre.dataset.lang ?? "";
      (pre.firstChild as HTMLElement).innerHTML = highlight(code, lang);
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
  };
  render(html);
  return { update: render };
}
