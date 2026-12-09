# Astrid 0.4.0 — Phase 0, the honesty pass

Three ways the app lied about what it was doing. All three are fixed.

## A read no longer asks for permission

`shell_run` is a High-risk tool because a shell can do anything, and the gate
treated every call as High. So `ls`, `cat`, `git status` — commands that
change nothing — each raised the approval popup. A prompt that appears for
everything is a prompt nobody reads.

A command now gates as Safe when, and only when, the whole line is one
read-only program with no operators:

| Runs free | Still asks |
|---|---|
| `ls -la`, `cat notes/todo.md`, `grep -rn todo .` | `ls; rm -rf notes` |
| `git status`, `git log`, `git diff` | `cat a > b` (redirection) |
| `find . -name '*.md'` | `find . -delete`, `git push` |
| `wc -l notes.md`, `head -20 log.txt` | `python3 script.py`, `mkdir x` |

The classifier is strict on purpose: any `;`, `&&`, `|`, `>`, `<`, `$(`, or
backtick means it is not a read and it asks. `sed` is excluded outright
because of `-i`. A false negative costs one tap; a false positive runs
something unwatched.

## A missing program is named before anything runs

On a phone there is no Python. `python3 script.py` used to produce exit 127
with empty stdout, which reads as "the tool is broken". Now the command is
checked against `PATH` first and fails with:

> `python3` is not installed on this device, so nothing ran. Python is not
> part of Android. Use the fs_* tools to read and write files, or a command
> that exists here.

Shell builtins (`cd`, `export`) and leading `VAR=value` are skipped, and if
`PATH` is unset the check abstains rather than guessing.

## A quoted path is a path

Models quote paths the way they would on a shell: `"notes/todo.md"`. The
resolver took the quotes literally, so the file was "not found" and the model
retried the same thing. One layer of matching `"`, `'` or backticks is now
stripped before resolution — after which the path still goes through
confinement, so `"../outside"` is refused exactly as `../outside` is.

## Verified

- 153 Android tests, 0 failures; the full Rust workspace green.
- A new bridge-level test asserts `ls` completes with no approval event, and
  the write-then-read test still sees one.
- Core in the APK reports 0.4.0; `versionCode` 40_000.

The write path to GitHub still has not run against the live API. Nothing in
this release changes that.

sha256: 3b16d74df1e55c04eda194c5138f496f99c707b40b1432ce100b3446ec180bf3
