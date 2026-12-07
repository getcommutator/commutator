# Agents at work: three chats from the sidebar get a message each and run side by side. Two finish, the third
# ("ask me", the mock's question run) stops and waits on the user, and the sidebar shows each change.
import os, sys
sys.path.insert(0, os.path.join(os.path.dirname(__file__), '..'))
import film

OUT = sys.argv[1]

# window points, read off a probe capture: the sidebar's Agents rows when each is clicked (a messaged chat
# moves up to the second row, under the one that needs attention) and the composer
ROWS = {"visuals": (120, 617), "keyboard": (120, 713), "downloads": (120, 713)}
COMPOSER = (660, 735)
TASKS = [
    ("visuals", "Run the visual tests and fix what drifted"),
    ("keyboard", "Fix the keyboard inset on iPad"),
    ("downloads", "Clean it up, but ask me before deleting anything"),
]

pointer, clicks, keys = [(0, (640, 420))], [], []
at = 500
for row, text in TASKS:
    pointer.append((at - 450, ROWS[row])); clicks.append(at)
    pointer.append((at + 350, COMPOSER)); clicks.append(at + 800)
    typed, end = film.typing(text, at + 1100, seed=len(text))
    keys += typed + [{"at": end + 250, "key": "enter"}]
    at = end + 900
pointer.append((at, (900, 260)))  # off the rows: resting on one opens its hover card
LENGTH = at + 7000

film.write(
    OUT, LENGTH, pointer=pointer, clicks=clicks, keys=keys,
    shots=[
        (0, 42, -20, 4.8, film.plane(400, 600), film.plane(520, 480)),
        (at - 600, 40, -16, 3.6, film.plane(150, 560), film.plane(260, 540)),
    ],
)
