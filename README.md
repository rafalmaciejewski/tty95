# tty95

A Windows 95 style desktop that runs inside your terminal.

![Typing tty95 in a terminal, the startup screen, opening a letter from My Computer, and running a command in a Terminal window](docs/demo.gif)

## Install

Paste this into your terminal, on macOS or Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/rafalmaciejewski/tty95/main/install.sh | sh
```

Then type `tty95` to start it. If the script says it changed your `PATH`, open a new terminal window first.

You need nothing else, not even `sudo`. The [script](install.sh) downloads the newest release for your computer, checks it and puts it in `~/.local/bin`.

### Other ways

With Homebrew:

```sh
brew tap rafalmaciejewski/tty95 https://github.com/rafalmaciejewski/tty95
brew install rafalmaciejewski/tty95/tty95
```

With Rust 1.95 or newer:

```sh
cargo install tty95
```

### Update or uninstall

| Installed with | Update | Uninstall |
| --- | --- | --- |
| Script | Run the install line again | `rm ~/.local/bin/tty95` |
| Homebrew | `brew upgrade tty95` | `brew uninstall tty95` |
| Rust | `cargo install tty95` | `cargo uninstall tty95` |

Uninstalling keeps your settings in `~/.config/tty95` and the files on your tty95 desktop in `~/.local/share/tty95`.

## What is inside

- **Programs:** Explorer, Notepad, Paint, Task Manager and a Terminal that runs your own shell.
- **Games:** Minefield, Solitaire and Defrag, an original puzzle.
- **Looks:** wallpapers, gradients, your own pictures, colour schemes and screensavers.

Files and processes are your real ones. Deleted files go to your system's trash.

## Good to know

- It looks best in **Ghostty**, **Kitty** and **WezTerm**. `tty95 --check` shows what your terminal can do.
- Alt+Tab or F6 switches windows, and Ctrl+Esc or F12 opens the Start menu. Start > Help lists more keys.
- Everything can be changed, including the Start menu: see [Settings](docs/settings.md).

Want to help? See [CONTRIBUTING.md](CONTRIBUTING.md).

[MIT licence](LICENSE). All art is original, and tty95 is not connected to Microsoft.
