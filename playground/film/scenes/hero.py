# The hero: the pointer springs to the composer and clicks, a prompt is typed and sent, then the pointer
# springs to the sidebar and opens another chat. The camera holds its angle; the focus moves from beat
# to beat. (make.sh opens chat-veil.)
import os, sys
sys.path.insert(0, os.path.join(os.path.dirname(__file__), '..'))
import film

COMPOSER, PINNED = (470, 736), (130, 235)  # window points

CLICK1 = 1000
keys, at = film.typing("Walk me through the streaming pipeline and run the tests", 1650)
SEND_AT = at + 250
TO_SIDEBAR = SEND_AT + 1500
CLICK2 = TO_SIDEBAR + 800
LENGTH = CLICK2 + 2600

film.write(
    sys.argv[1], LENGTH,
    pointer=[(0, (1010, 380)), (200, COMPOSER), (TO_SIDEBAR, PINNED)],
    clicks=[CLICK1, CLICK2],
    keys=keys + [{"at": SEND_AT, "key": "enter"}],
    shots=[
        (0, 40, -28, 6.2, (-0.55, 0.35), (-0.55, 0.35)),                # the window, lights first
        (500, 39, -26, 5.9, (-0.05, -0.82), (-0.25, -0.15)),            # the composer
        (SEND_AT + 150, 40, -27, 6.0, (0.15, 0.25), (-0.15, 0.05)),     # the reply streams in
        (TO_SIDEBAR - 100, 40, -29, 6.0, (-0.78, 0.41), (-0.4, 0.15)),  # the sidebar
        (CLICK2 + 300, 39, -26, 5.9, (0.1, -0.45), (-0.15, -0.15)),     # the chat it opened
    ],
)
