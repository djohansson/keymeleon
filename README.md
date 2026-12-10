# <img src="icons/keymeleon.png" width="40" alt=""> Keymeleon

Keymeleon sets the keyboard layout to match the physical keyboard you're typing on. It works on Windows and macOS, and it also covers typing through Parsec.

## Install

**Windows** (needs Rust, which you already have): double-click `windows\install.cmd`.
The installer builds the app and copies it to `%LOCALAPPDATA%\Keymeleon`. It also sets the app to start when you sign in and turns off "different input method for each app window".

**macOS**: in Terminal, run `mac/install.sh`.
The installer builds the agent, installs it to `~/Applications`, and sets it to start at login. It also turns off "Automatically switch to a document's input source". macOS then asks you to allow **Input Monitoring**. That one click can't be automated, because Apple requires it for any app that can see which keyboard is in use.

Running either installer again updates the app. To remove it, run `install.cmd -Uninstall` on Windows or `install.sh uninstall` on macOS.

## Using it

The app needs no configuration. It learns from you:

1. Type on a keyboard. If the layout is wrong, switch it once the way you do today (Win+Space or Ctrl+Space).
2. Keymeleon remembers that keyboard → that layout and briefly confirms it.
3. From then on, the layout switches automatically when you type on that keyboard, or as soon as it's connected (for example when the monitor's KVM switches over).

**Parsec** input counts as its own "keyboard" on each computer. On the work PC, switch once to your home layout while connected from home. On the home PC, switch once to Swedish while connected from work. Both are remembered.

Keymeleon shows a chameleon in the tray or menu bar (grey or dimmed while paused); hover it to see the active layout. Its menu lets you:
- set a layout for the current keyboard explicitly
- forget a remembered keyboard
- pause the app

Each computer learns separately. That's what you want, because each one sees different keyboards.

## Known limits

- **First key on a different keyboard (Windows).** The very first key you type on a different keyboard can still come out in the old layout, because Windows reports the device at the same moment it delivers the key. A keyboard connected through the KVM avoids this, because the switch happens as soon as it connects.
- **Admin windows (Windows).** A normal app isn't allowed to change the layout of windows running as administrator.
- **Autotype and AutoHotkey.** Their keys are only treated as remote (Parsec) input when no physical keyboard has been used for 30 seconds. This keeps password-manager autotype from flipping your layout.
- **Language bar (Windows).** The Windows installer turns off "Use the desktop language bar" if you had it on.

## Reading the Rust code

Read the files in this order:
- `windows/src/engine.rs`: all the decision logic, in plain Rust with unit tests. Run `cargo test --lib` to try it.
- `windows/src/config.rs`: the saved-settings file and parsing of device names.
- `windows/src/main.rs`: the Windows part, which covers raw keyboard input, the tray icon, the menu and switching layouts.

The icons are drawn by `icons/make-icons.ps1` (Windows, `pwsh`). Re-run it after changing the drawing and commit the PNGs.

The comments explain Rust ideas in C# terms where it helps (`Option` vs null, `RefCell`, iterators vs LINQ).
