# Settings

Most settings can be changed inside tty95, in Start > Settings > Display. All of them are kept in one file:

```
~/.config/tty95/config.toml
```

tty95 writes the file the first time it starts. Open it with Start > Settings > Settings File or any editor. Changes show up within a second, without a restart.

- If you make a mistake, tty95 tells you and keeps the settings it had.
- tty95 writes the file again when you change something in the desktop, so comments you add are not kept.
- If `XDG_CONFIG_HOME` is set, the file is in that folder instead of `~/.config`.

## Example

```toml
scheme = "Night Shift"
screensaver = "Pipes"
screensaver_minutes = 10

[background]
kind = "gradient"
from = "#003060"
to = "#40a0c0"
direction = "down"

[desktop]
icons = ["computer", "bin", "terminal", "solitaire"]

[desktop.places]
"app:solitaire" = [3, 0]

[taskbar]
start_menu = [
    { label = "&Games", icon = "folder", items = ["defrag", "minefield", "solitaire"] },
    { label = "&Htop", command = "htop" },
    "terminal",
    "-",
    "run",
]
```

## General

| Setting | Values |
| --- | --- |
| `scheme` | `Standard`, `Pine Forest`, `Terracotta`, `Overcast`, `Night Shift` |
| `splash` | `false` to start without the startup screen |
| `screensaver` | `(None)`, `Starfield`, `Pipes`, `Bouncing Logo` |
| `screensaver_minutes` | Minutes without input before the screensaver starts, or `0` for never |
| `solitaire_draw_three` | `true` to turn three cards at a time |

## Background

`kind` decides which other settings `[background]` needs:

| `kind` | Other settings |
| --- | --- |
| `picture` | `name`: `Field` or `Harbour` |
| `colour` | `colour`: such as `#008080`, or empty for the colour of the scheme |
| `gradient` | `from` and `to`: colours. `direction`: `down`, `across` or `diagonal` |
| `file` | `path`: a PNG, JPEG, GIF, BMP or WebP picture. `fit`: `fill`, `fit`, `stretch`, `tile` or `centre` |

## Desktop icons

`icons` lists the programs shown on the desktop. You can also right-click the desktop and choose Icons, or right-click an icon to remove it.

`[desktop.places]` holds the column and row of each icon, counted from the top left. tty95 fills it in when you drag icons. Icons without an entry take the free places.

## Start menu

Each line of `start_menu` is one of these:

| Line | What it is |
| --- | --- |
| `"notepad"` | A program |
| `"-"` | A separator |
| `{ label = "&Htop", command = "htop" }` | A command, run in a Terminal window |
| `{ label = "&Tools", items = [ ... ] }` | A submenu |

The `&` goes before the shortcut letter. Lines with a label can also have an `icon`.

These are the programs: `computer`, `bin`, `web`, `terminal`, `notepad`, `paint`, `minefield`, `solitaire`, `defrag`, `explorer`, `taskman`, `display`, `config`, `help`, `run`, `shutdown`.
