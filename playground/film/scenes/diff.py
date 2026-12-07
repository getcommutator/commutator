# Diffs and review: the veil chat with its project in a real git repository (make.sh points the demo's
# commutator project at it, COMMUTATOR_DEMO_REPO). The pointer opens Changes, the diff of the working
# tree slides in, a comment goes on a changed line, and it is added to the composer for the next message.
import os, subprocess, sys, textwrap
sys.path.insert(0, os.path.join(os.path.dirname(__file__), '..'))
import film

OUT = sys.argv[1]
REPO = f"{OUT}/repo"

BEFORE = textwrap.dedent('''\
    //! The streaming veil: rows still being written fade in under a soft mask, so a reply
    //! that arrives in bursts reads as one motion instead of a flicker.

    use std::time::Duration;

    /// How long a fresh row takes to reach full ink.
    pub const FADE: Duration = Duration::from_millis(240);

    pub struct Veil {
        rows: Vec<Row>,
    }

    struct Row {
        born_ms: u64,
        text: String,
    }

    impl Veil {
        pub fn push(&mut self, now_ms: u64, text: &str) {
            self.rows.push(Row { born_ms: now_ms, text: text.to_owned() });
        }

        /// 0 when the row was just written, 1 once it has settled.
        pub fn opacity(&self, row: usize, now_ms: u64) -> f32 {
            let age = now_ms.saturating_sub(self.rows[row].born_ms) as f32;
            (age / FADE.as_millis() as f32).min(1.0)
        }

        pub fn text(&self, row: usize) -> &str {
            &self.rows[row].text
        }
    }
''')
AFTER = (BEFORE
    .replace("Duration::from_millis(240)", "Duration::from_millis(180)")
    .replace("    rows: Vec<Row>,\n", "    rows: Vec<Row>,\n    /// Rows shorter than this skip the fade: a one-word row shouldn't shimmer.\n    min_chars: usize,\n")
    .replace("        let age = now_ms.saturating_sub(self.rows[row].born_ms) as f32;\n        (age / FADE.as_millis() as f32).min(1.0)\n",
             "        let row = &self.rows[row];\n        if row.text.chars().count() < self.min_chars {\n            return 1.0;\n        }\n        let t = (now_ms.saturating_sub(row.born_ms) as f32 / FADE.as_millis() as f32).min(1.0);\n        // ease out: quick to appear, slow to settle\n        1.0 - (1.0 - t).powi(3)\n"))
assert AFTER.count("\n") == BEFORE.count("\n") + 7, "a replacement missed"

def git(*args): subprocess.run(["git", "-C", REPO, *args], check=True, capture_output=True)
os.makedirs(f"{REPO}/crates/ui/src", exist_ok=True)
path = f"{REPO}/crates/ui/src/veil.rs"
open(path, "w").write(BEFORE)
git("init", "-q", "-b", "veil-fade")
git("add", ".")
git("-c", "user.name=dev", "-c", "user.email=dev@localhost", "commit", "-q", "-m", "Streaming veil")
open(path, "w").write(AFTER)

# beats; the targets are window points, read off probe captures
PANE = (1180, 20)   # the toolbar's right-pane toggle
DIFFS = (963, 419)  # the pane's Diffs
LINE = (755, 279)   # the FADE line's gutter, where its comment + shows
CLICK1, CLICK2, CLICK3 = 1000, 2200, 3800
keys, at = film.typing("Keep 240 ms for long rows, 180 feels rushed there", CLICK3 + 700)
ADD_AT = at + 300
LENGTH = ADD_AT + 2400

film.write(
    OUT, LENGTH,
    pointer=[(0, (700, 420)), (200, PANE), (CLICK1 + 300, DIFFS), (CLICK2 + 400, LINE)],
    clicks=[CLICK1, CLICK2, CLICK3],
    keys=keys + [{"at": ADD_AT, "key": "enter"}],
    shots=[
        (0, 42, -24, 4.8, film.plane(700, 300), film.plane(700, 360)),
        (CLICK1 + 300, 41, -22, 4.4, film.plane(920, 220), film.plane(880, 280)),
        (CLICK2 + 300, 41, -24, 4.0, film.plane(950, 280), film.plane(920, 300)),
        (ADD_AT + 300, 42, -24, 4.8, film.plane(600, 600), film.plane(650, 470)),
    ],
)
