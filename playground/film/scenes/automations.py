# Automations: Settings › Automations with four on the list. The pointer opens New automation, picks the
# Morning brief template, which fills the name, the prompt and weekdays at 09:00, and creates it; the new
# row lands at the bottom of the list. (make.sh opens settings/automations.)
import datetime as dt, json, os, sys
sys.path.insert(0, os.path.join(os.path.dirname(__file__), '..'))
import film

OUT = sys.argv[1]

# the list it starts from, in the engine's automations.json, next runs as their schedules say
now = dt.datetime.now().astimezone()
def iso(t): return t.astimezone(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
def next_daily(hh, mm, weekdays=()):
    t = now.replace(hour=hh, minute=mm, second=0, microsecond=0)
    while t <= now or (weekdays and (t.isoweekday() % 7) not in weekdays):
        t += dt.timedelta(days=1)
    return t
def automation(n, name, prompt, schedule, next_run, harness="claude-code", worktree=False):
    return {"id": f"auto-{n}", "name": name, "prompt": prompt, "enabled": True, "schedule": schedule,
            "spaceId": "space-commutator", "worktree": worktree, "harness": harness, "access": "full-access",
            "nextRun": iso(next_run), "lastRun": iso(next_run - dt.timedelta(days=1)),
            "createdAt": iso(now - dt.timedelta(days=9))}
automations = [
    automation(1, "Triage new issues", "Read the issues opened since yesterday, label them and draft replies.",
               {"kind": "daily", "at": "09:00", "weekdays": [1, 2, 3, 4, 5]}, next_daily(9, 0, (1, 2, 3, 4, 5))),
    automation(2, "Bump dependencies", "Update the dependencies, run the tests and open a PR if they pass.",
               {"kind": "daily", "at": "02:00", "weekdays": []}, next_daily(2, 0), worktree=True),
    automation(3, "Summarise last week's PRs", "Summarise the pull requests merged last week for the changelog.",
               {"kind": "cron", "line": "0 10 * * 1"}, next_daily(10, 0, (1,)), harness="codex"),
    automation(4, "Watch CI on main", "If main's CI is red, find the failing test and propose a fix.",
               {"kind": "interval", "minutes": 30}, now + dt.timedelta(minutes=12)),
]
json.dump({"automations": automations, "runs": []}, open(f"{OUT}/demo/profiles/local/automations.json", "w"))

NEW, TEMPLATE, CREATE = (1010, 91), (197, 646), (1033, 709)  # window points
CLICK1, CLICK2, CLICK3 = 1100, 2600, 4300
LENGTH = CLICK3 + 2600

film.write(
    OUT, LENGTH,
    pointer=[(0, (760, 420)), (250, NEW), (CLICK1 + 500, TEMPLATE), (CLICK2 + 700, CREATE)],
    clicks=[CLICK1, CLICK2, CLICK3],
    keys=[],
    shots=[
        (0, 42, -24, 4.6, film.plane(840, 200), film.plane(800, 220)),           # the list
        (CLICK1 + 250, 41, -22, 4.4, film.plane(360, 420), film.plane(520, 400)),  # the editor, its templates
        (CLICK2 + 250, 41, -24, 4.4, film.plane(420, 160), film.plane(560, 300)),  # the brief it filled in
        (CLICK2 + 900, 41, -22, 4.2, film.plane(900, 620), film.plane(760, 560)),  # the schedule and Create
        (CLICK3 + 300, 42, -24, 4.6, film.plane(840, 420), film.plane(800, 330)),  # the new row
    ],
)
