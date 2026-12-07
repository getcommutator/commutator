# Demo states: `make demo` for testing UI and shooting the site

## Intent

Any UI change should be one command away from being seen on a familiar, filled-in app: projects,
chats in every status, pull requests, long markdown answers. Today that takes three hand-typed
commands, one dataset, and (until 63732ab) a binary that re-launched itself into a pile of windows.
The same states feed the landing page's screenshots, desktop and phone, so the site stops being
assembled by hand.

Users: the person, clicking around a state in a visible window; agents, shooting a state after a
change and showing the PNG in the chat (Commutator's `show_image`).

## Goals

- Several named **states** of the whole app, shared by desktop and phones, defined once in
  `commutator-client`'s demo module (fixtures + transcripts).
- `make` targets in the existing `Makefile`:

  ```sh
  make demo                                  # STATE=full, desktop window
  make demo STATE=markdown THEME=github-dark SIDEBAR=compact CHAT=chat-md-readme
  make demo-shot STATE=markdown              # → target/demo-shots/markdown-commutator-dark.png
  make demo-shot STATE=all                   # every state × commutator-light/dark (site)
  make demo-ios STATE=markdown THEME=nord    # iOS simulator, -demo <state>
  make demo-list                             # states (with descriptions) and theme ids
  ```

- `THEME` takes any built-in theme variant id (`crates/theme/src/builtins.rs`: `github-dark`,
  `catppuccin-latte`, `nord`, …); `light` / `dark` are short for `commutator-light` / `-dark`.
  The variant's own appearance decides light or dark.
- `SIDEBAR=compact|regular`, `CHAT=<chat id>` (the chat that opens; each state names a default).
- Isolation: each run seeds a fresh `target/demo/<state>` data dir, embeds its engine
  (`COMMUTATOR_EMBED_ENGINE=1`), and uses its own IPC port. The person's Commutator, its data and
  its engine are never touched. A new `make demo` closes the previous demo window (as `make run`
  does), so windows don't pile up.
- Deterministic: the same state and theme give the same picture (fixed clock offsets, no live
  agents, no network).

## States (first set)

| State | What it shows |
|---|---|
| `full` | Today's site demo (`DemoFixture::Standard`): devices, projects, pinned, every status, PRs open/merged/closed, side chats, subagents. |
| `markdown` | Chats whose replies are README-like markdown: headings h1–h6, lists (nested, task), tables, code (several languages), quotes, links, rules, images; one short, one long. Bodies live as `.md` files next to the fixtures (`include_str!`). |
| `empty` | First run: no projects, no chats (`DemoFixture::NoProjects`). |
| `load` | Hundreds of chats, a huge transcript (`TranscriptScale::Huge`). |
| `edge` | Long titles, CJK, errors, a failed send, an offline remote device, a chat asleep. |

Light/dark, the theme and the compact sidebar are parameters on top of any state, not states.

## Constraints

- **Desktop has no in-process simulated host.** The desktop UI drives a real engine
  (`crates/ui/src/state.rs`), unlike the phones' `DemoHost`. So a desktop state is a data dir
  seeded by `write_desktop_demo(dir, state)` plus the embedded engine, as `site-shot` does now.
  The engine must not try to run agents for demo chats (they're static) and the window must reach
  `ConnectionStatus::Ready` without the environment setup taking over the shot.
- **Phones** already pick a fixture from launch arguments (`AppModel.demoOptions()` on iOS, its
  Android twin). They gain `-demo <state>`; the old flags (`-no-projects`, `-huge`, …) keep
  working as aliases so existing UI tests don't change.
- A background engine re-runs `current_exe()`; any demo binary must embed (the bug behind 63732ab).
- The working tree is shared with parallel sessions: new files and targeted edits only.

## Approaches

- **A. States in Rust, long texts in `.md` files (chosen).** One `DemoState` list in
  `commutator-client` drives both `write_desktop_demo` and `DemoHost`; markdown bodies are files.
  Compiler-checked, one source for every platform. Cost: a new state is a Rust edit (states rarely
  come without UI changes anyway).
- B. States as data files (JSON + `.md`). New states without recompiling, but a schema and loader
  for transcripts (tool calls, subagents, PRs, statuses), and errors only show at launch. Dropped:
  much more work for little gain.
- C. Snapshot the person's real data dir. Dropped: private chats, can't go on the site, not
  reproducible.

## Shots

`make demo-shot` uses the existing capture hook (`COMMUTATOR_CAPTURE_WINDOW`,
`COMMUTATOR_CAPTURE_SIZE`, fixture builds only) and writes
`target/demo-shots/<state>-<theme>.png`. It waits for `Ready` and for the opened chat to lay out
instead of a fixed delay where the hook allows it. Phone shots: `xcrun simctl io booted screenshot`
after `make demo-ios`. An agent shows each PNG in the chat after shooting it.

## Non-goals

- Pixel-diff regression tests in CI (golden images). Possible later on top of `demo-shot`.
- Android emulator target. Android keeps its `-demo` path; a `make demo-android` can follow.
- Interactive state switching inside a running app.

## Left to the builder

- How `write_desktop_demo` takes a state (an enum argument; `DemoFixture` may grow into it).
- How the engine is kept from starting agents / environment setup for a demo dir.
- The exact chat ids and markdown bodies of `markdown` and `edge`.
- How `make demo` finds and closes the previous demo window (pid file in `target/demo/`).
