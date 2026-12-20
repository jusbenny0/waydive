# Porting to macOS and Windows

waydive is Linux/KDE only. The design carries over; each layer has a
native counterpart. The Rust core (`rust/waydive-core`: geometry, safety rules,
key parsing, model reply parsing) is platform-independent and can be reused
as is.

| Layer | KDE Wayland (this project) | macOS | Windows |
|---|---|---|---|
| Element tree | AT-SPI over D-Bus (`atspi` crate) | Accessibility API: `AXUIElement` (`AXChildren`, `AXRole`, `AXTitle`, `AXFrame`, `AXPress`) | UI Automation (`IUIAutomation`, `TreeWalker`, control patterns `Invoke`, `Value`, `Toggle`) |
| Turning it on | switch `org.a11y.Status.IsEnabled` | the app must be allowed in *Privacy & Security → Accessibility* (one-time user grant) | always on, no permission |
| Coordinates | window-local, window position from KWin | global screen points (top-left origin); Retina = 2 px per point | global physical pixels; per-monitor DPI awareness must be declared |
| Clicking | uinput + closed loop (acceleration) | `CGEventCreateMouseEvent` / `CGEventPost`, absolute and exact | `SendInput` with `MOUSEEVENTF_ABSOLUTE`, exact; or UIA `Invoke` |
| Typing Unicode | AT-SPI insert or clipboard | `CGEventKeyboardSetUnicodeString` or `AXValue` | `SendInput` with `KEYEVENTF_UNICODE` or UIA `ValuePattern.SetValue` |
| Screenshot | Spectacle | ScreenCaptureKit (needs *Screen Recording* permission) | `Windows.Graphics.Capture` or GDI BitBlt |
| Confirmation dialog | zenity | `NSAlert` / `osascript display dialog` | `MessageBox` / `TaskDialog` |
| Window list, focus | KWin via kdotool / D-Bus | `CGWindowListCopyWindowInfo`, `NSRunningApplication.activate` | `EnumWindows`, `SetForegroundWindow` (restricted, may need `AttachThreadInput`) |
| Rust crates | `atspi`, `zbus`, `evdev` | `accessibility-sys`, `core-graphics`, `objc2` | `windows` (UIAutomation, Win32 Input) |

## What stays the same

* Safety policy, confirmation before risky actions, audit log, dry-run.
* MCP server and tool names, so Claude Code works unchanged.
* Model side: element list for text models, screenshot + point for vision
  models, the same coordinate conversion idea (image → screen).

## What is easier or harder

* **Easier on macOS and Windows:** absolute pointer and Unicode typing are
  exact, so the closed-loop pointer and clipboard fallback are unnecessary;
  global coordinates are available directly.
* **Harder on macOS:** two user permissions (Accessibility, Screen Recording)
  that the user grants per binary; Electron/web apps expose sparse trees
  unless `AXManualAccessibility` is set.
* **Harder on Windows:** UAC-elevated windows cannot be driven from a
  non-elevated process (good for safety, but tasks fail silently); focus
  stealing rules limit `SetForegroundWindow`.
* Terminal and password detection need per-platform names (Terminal/iTerm,
  Windows Terminal/conhost; `AXSecureTextField`, UIA `IsPassword`).

## Suggested structure

A `Desktop` trait in Rust (`observe`, `screenshot`, `click`, `type_text`,
`key`, `scroll`, `launch`, `focus_window`) with one implementation per
platform behind `cfg(target_os)`; core and MCP server shared.
