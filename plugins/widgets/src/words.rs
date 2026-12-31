//! What the model reads about widgets.

/// After a message in which the user wrote the word.
pub(crate) const NOTE: &str = "The user's message has the word \"widget\". They may well mean \
    something else, such as a widget in their own project, so go by the rest of the message. If \
    they mean a widget for Servo: that is a small program that adds an entry, a line, a page, or \
    a slash command to Servo's own interface. Run `widget guide` with the `bash` tool to learn \
    how to make one.";

/// After `/widgets new`, which leaves no doubt.
pub(crate) const NOTE_NEW: &str = "The user asks for a widget for Servo with `/widgets new`: a \
    small program that adds an entry, a line, a page, or a slash command to Servo's own \
    interface. Run `widget guide` with the `bash` tool to learn how to make one.";

pub(crate) const SUMMARY: &str =
    "Make a widget: a small program that adds something to Servo's own interface.";

pub(crate) const USAGE: &str = "usage: widget guide
       widget check <folder>
       widget add <folder>";

pub(crate) const HELP: &str = "`widget guide` says how to write a widget. `widget check` tries
one, and `widget add` asks the user to turn it on.

Exit codes: 0 on success, 2 when the command or the folder is refused, 1 for any other
failure.";

pub(crate) const CHECK: &str = "usage: widget check <folder>

Start the widget in <folder> in the sandbox it will have, send it a recorded session, and print
what it draws and what is wrong with it. It shows the user nothing. A site it names is reached
only once the user has turned the widget on, so here every request to one fails.

Exit codes: 0 when nothing is wrong, 1 when something is, 2 when the folder is refused.";

pub(crate) const ADD: &str = "usage: widget add <folder>

Ask the user to turn on the widget in <folder>, and wait for their answer. They see what it draws,
what it reads, the sites it reaches, and its program. After a yes, Servo has its own copy in
~/.servo/widgets, and the widget is on. The name of the folder is the name of the widget, and a
name that is taken means a change to that widget.

Exit codes: 0 when it is on, 1 when the user said no or for another failure, 2 when the folder
is refused.";

pub(crate) const GUIDE: &str = r#"A widget is a folder with a widget.json and a program. Servo starts the program while the
session is on the user's screen, tells it what happens, and draws the rows it describes.

1. Make the folder in $TMPDIR. Its name is the widget's: 1 to 32 lowercase letters, digits,
   and -. To change a widget, copy it from ~/.servo/widgets/<name>, which you can't write in.
2. Run `widget check <folder>`, and mend what it says.
3. Run `widget add <folder>`, which asks the user to turn it on.

widget.json
  about    what it shows, in one line (required)
  run      the program and its arguments (required), such as ["python3", "main.py"]. Use what
           this computer has, and nothing that has to be installed
  line     where its line stands: top, below_title, above_field, below_field, or bottom.
           The user can move it
  entry    true for a few words beside the model's name
  page     the title of a page, which its command opens
  command  { "name": "staging", "about": "Look at staging" } for a slash command
  reads    what it wants to know, from the list below. The user sees it, so ask for no more
           than it needs
  sites    the hosts it reaches over HTTPS, such as ["status.example.com"]
  every    seconds between two ticks, 1 or more
It needs a line, an entry, or a command.

Each line on standard input is one JSON object, and so is each line it prints. An object with an
`id` wants an answer with the same `id` within 2 seconds. Flush after each line.

What it gets                                                   when `reads` has
  initialize     {"project": folder or null, "state": folder}  answer {} within 10 seconds
  tick           {"time": seconds since 1970}                  at the start, then as `every` says
  slash.run      {"args": "what stands after the command"}     answer as below
  press          {"id": "of the button"}                       answer as below
  shutdown       {}                                            answer {}, then exit
  turn.started   {}                                            turns
  turn.ended     {"reason": "completed", "seconds": 41}        turns
  command.ended  {"name": "cargo", "exit_code": 0,             commands
                  "seconds": 3}
  files.changed  {"files": [{"path": "src/a.rs",               files, of the last turn
                  "status": "modified", "added": 3, "removed": 1}]}
  usage.changed  {"model": "...", "input_tokens": 900,         usage, of this session
                  "output_tokens": 80, "cost_usd": 0.12}
  pull_request   {"pull_request": null or {"number": 7,        pull_request, of this branch
                  "title": "...", "url": "...", "state": "open",
                  "checks": [{"name": "test", "state": "failed"}]}}
  costs          {"today_usd": 1.5, "week_usd": 9.2,           costs, of all sessions
                  "month_usd": 31}
  message        {"from": "user" or "model", "text": "..."}    messages
A check's state is running, passed, failed, or skipped. cost_usd can be null. With `output` in
`reads`, command.ended also has "command" and "output". With `project` it can read the project's
files, but none that git ignores. The user is asked about messages and output by themselves, and
can refuse only those.

What it prints
  {"method": "show", "params": {"line": [row, ...], "entry": row, "page": page}}
      What is left out stays as it is, and null takes it away. A line has 1 to 4 rows.
  {"id": 3, "result": {"text": "Said to the user", "fill": "Put in the message field"}}
      Both can be left out. The user sends the message or doesn't.
A row is a list of pieces:
  "plain text"
  {"text": "3 failed", "color": "red"}
  {"bar": 0.4, "width": 12, "color": "green"}
  {"spinner": true}
  {"button": "Ask why", "fill": "Why did the test check fail?"}
  {"button": "Skip", "press": "skip"}
The colors are bright, dim, faint, green, red, amber, blue, and cyan. Name one only where it
means something, and leave text without one as it is. Escape codes are dropped.
A page is {"summary": "3 files", "rows": [{"id": "a", "row": row, "detail": [row, ...],
"button": button}]}. The user goes through its rows with the arrow keys, and Enter presses the
button of the one they are on.

It runs in a sandbox. It can write only in the `state` folder, reads no secrets and no environment
of the user's, and reaches only its `sites`, through the proxy that HTTPS_PROXY names. It is
stopped at 256 MB. After it failed 3 times it stays off until /reload. Servo draws at most 4
changes a second.

A line is as wide as the terminal, which can be 60 columns, and Servo puts the widget's name at
its right end. Put what matters first.

An example, with "line": "above_field", "reads": ["turns"], and "every": 1:

import json, sys, time

def send(message):
    print(json.dumps(message), flush=True)

started = None
for line in sys.stdin:
    event = json.loads(line)
    method = event["method"]
    if method == "turn.started":
        started = time.time()
    elif method == "turn.ended":
        started = None
    if method in ("tick", "turn.started", "turn.ended"):
        row = None
        if started is not None:
            row = [[{"text": "Working for ", "color": "dim"}, f"{time.time() - started:.0f} s"]]
        send({"method": "show", "params": {"line": row}})
    if "id" in event:
        send({"id": event["id"], "result": {}})
    if method == "shutdown":
        break
"#;
