# Waydive on Windows

Status 21. 12. 2026: the Windows backend is written and **type-checks**
(`cargo check --target x86_64-pc-windows-gnu`, all crates, tests and
examples; done on Linux with the official rustc 1.100.1 and its
windows-gnu std, with `rustup` it is `rustup target add
x86_64-pc-windows-gnu`), but it has **never been linked or run on Windows**. Everything
below marked "not verified" is what the first run on a real Windows has to
show. The shared core (safety rules, key mapping, UIA role mapping, text
input plan, app ids) is unit tested on Linux.

## What it uses

| Task | Linux (KDE) | Windows |
|---|---|---|
| Read the window | AT-SPI over D-Bus | UI Automation (`IUIAutomation`, one cached subtree read per observe) |
| Element actions | AT-SPI Action | UIA patterns: Invoke, Toggle, SelectionItem, ExpandCollapse |
| Focus, insert text | AT-SPI | UIA `SetFocus`, `ValuePattern.SetValue` (only into an empty field) |
| Pointer | uinput, closed loop | `SendInput` absolute moves, same closed loop (`GetCursorPos`) |
| Keys | uinput | `SendInput` virtual keys |
| Text | AT-SPI insert, uinput keys, clipboard paste | unicode key events (`KEYEVENTF_UNICODE`): any language, no clipboard; a newline is Shift+Enter (does not send in chat apps) |
| Windows | kdotool (KWin) | `GetForegroundWindow`, `EnumWindows`, `SetForegroundWindow` |
| Popup menus | separate AT-SPI toplevels | top-level windows of class `#32768` of the same process |
| Screenshot | Spectacle | GDI `BitBlt` of the window rectangle |
| Confirmation | zenity, default Deny, 60 s timeout = Deny | system message box (`WTSSendMessageW`), default No, 60 s timeout = No |
| Apps | `.desktop` files | Start-menu shortcuts + notepad, explorer, settings, calculator, paint |
| User folders | `user-dirs.dirs` | shell known folders (also when redirected to OneDrive), fallback `%USERPROFILE%\Downloads` etc.; "Stažené" works too |
| Audit log | `~/.local/state/waydive` | `%LOCALAPPDATA%\waydive` |
| Menu actions (`app_actions`) | KDE apps over D-Bus | not available (the tool says so) |
| Benchmark (`waydive bench`) | KDE apps | not available |

The MCP server has the same 17 tools with the same names and arguments; the
instructions and `guide` recipes are Windows ones (Explorer, Notepad,
Settings, terminals, file dialogs).

Safety rules added for Windows (tested in `waydive-core/src/safety.rs`):
terminals (`cmd.exe`, PowerShell, `pwsh`, Windows Terminal, `conhost`, WSL)
ask before any typing; sign-in, UAC and Windows Security windows, `regedit`,
`mmc` ask before anything; typed text with `del /s`, `rd /s`, `format c:`,
`Remove-Item -Recurse`, `reg delete`, `iwr … | iex`, `Set-ExecutionPolicy`,
`Start-Process -Verb RunAs` asks; `win+r`, `win+x`, `win+l` ask. Launchers:
anything in Start search and in the Run dialog asks; in Explorer, typing
text that would start a program (an interpreter such as `powershell`,
`mshta`, `rundll32` as the first word, or a path ending in `.exe`, `.bat` …)
into the address bar asks. `open_path`
refuses files Windows would run (`.exe`, `.bat`, `.ps1`, `.lnk`, `.msi` …).
`launch_app` starts only ids from `list_apps`, through the shell, so no
command line is ever built from model output.

## Install (Windows 10/11)

1. Rust: install `rustup-init.exe` from <https://rustup.rs>. The default
   (MSVC) toolchain needs the free "Build Tools for Visual Studio" with the
   C++ workload; without them choose the GNU toolchain:
   `rustup default stable-x86_64-pc-windows-gnu`.
2. Build, in PowerShell. The Windows code is only on the branch `windows`
   (not in `main` yet), hence `-b windows`:

   ```powershell
   git clone -b windows https://github.com/jusbenny0/waydive
   cd waydive\rust
   cargo build --release            # -> target\release\waydive.exe
   .\target\release\waydive.exe apps notepad
   ```

3. Register in Claude Code (user scope, all projects):

   ```powershell
   claude mcp add --scope user waydive -- "$PWD\target\release\waydive.exe" mcp
   claude mcp list                  # waydive: ✓ Connected
   ```

   Trial run that sees the desktop but changes nothing: add
   `-e WAYDIVE_DRY_RUN=1` before `--`. Remove with
   `claude mcp remove --scope user waydive`.
4. In a new Claude Code session, say e.g. „Otevři v Průzkumníku složku
   Stažené soubory a řekni mi, jaké PDF tam jsou.“

No administrator rights are needed and none should be used: run Claude Code
and waydive as a normal user.

## First run on Windows: what to check

| # | Check | Pass when |
|---|---|---|
| 1 | `cargo build --release` | builds (only `cargo check` has been run so far) |
| 2 | `waydive apps` | lists Start-menu apps and the user folders |
| 3 | `observe` in Explorer and Notepad (dry run) | buttons, list items and the text area listed with sensible names; coordinates on the elements (compare with a screenshot); speed |
| 4 | click, type Czech text in Notepad | text appears exactly, the pointer lands on the element at 100 % and 125 % display scaling |
| 5 | right click → context menu | listed first (`popup open`) |
| 6 | `focus_window` | the window comes to the front (Windows may refuse; the tool then says so) |
| 7 | `type_text` into PowerShell | the confirmation box opens with No as default; No and the 60 s timeout both refuse |
| 8 | `screenshot` + `click_in_screenshot` | the point maps onto the right pixel |
| 9 | an app started as administrator | waydive cannot control it (UIPI); it should fail visibly, not click elsewhere |

### The same as a script

`scripts\windows-check.ps1` goes through rows 1–8 as far as a script can
(row 9 needs an app started as administrator and stays manual). From the
`waydive` folder:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\windows-check.ps1
# -SkipBuild: use the existing waydive.exe; -SkipTimeout: skip the 60 s wait in row 7
```

- It asks for `ano`, then waits until the mouse has not moved for 15 s.
  Do not touch the mouse or keyboard while it runs, except in row 7: the
  first confirmation box gets **No** (Ne), the second one is left alone
  until it times out (60 s).
- It opens only its own windows: Explorer in a test folder, Notepad with a
  test file (nothing is saved), one PowerShell window; it closes them at
  the end.
- Results go to `C:\waydive-vysledky\<time>\`: `summary.txt` (one line per
  row, plus Windows version, display scaling and commit), the outputs of
  every call with its time in ms, and the screenshots. The folder can be
  read from Linux on the same disk.
- Row 3 runs with `WAYDIVE_DRY_RUN=1` (nothing is changed); rows 4–8 act.

Written on Linux and not run yet: Windows PowerShell 5.1 syntax, checked
only by reading. If the script itself fails, `summary.txt` ends with
`stopped: ERROR` and the message.

## Known limits (expected, not verified)

- Windows of programs running as administrator, the UAC prompt and the
  lock screen cannot be read or controlled from a normal-user process.
- `SetForegroundWindow` is restricted by Windows; `focus_window` may fail
  when another app holds the foreground.
- UWP/WinUI apps expose UIA well; old custom-drawn apps may show an empty
  tree: use `screenshot` + `click_in_screenshot`.
- Very large lists (thousands of files) are read up to 4000 elements.
- The screenshot copies the screen area of the window, so anything on top
  of it would be captured too (the window is the foreground one).
