# KawaraWM

English | [日本語](README.md)

> **KawaraWM is in early development (alpha).** Settings and behavior may change. I develop KawaraWM in my spare time, so replies and fixes may take a while. Please report bugs or errors in these instructions in the [issue tracker](https://github.com/backspec3/kawara-wm/issues).

KawaraWM is a tiling window manager for River 0.4 and 0.5, written in Rust. It draws a wallpaper and a panel on every display, and includes a game mode and Waydroid integration.

All displays show the same project, numbered 1 through 9. A session normally starts on project 1. With restore at login enabled, it can reopen the previous windows and return to your previous project. Windows tile separately on each project and display. Choose a grid, a main window with a stack, or one window at a time.

Dialogs open over their parent window, on the same project and display. Apps keep running when you switch projects, and switching back restores that project's windows and focus.

[Getting started](#getting-started) · [Controls](#controls) · [Game mode](#game-mode) · [Android mode](#android-mode) · [Project sessions](#project-sessions) · [Settings](#settings) · [Development](#development)

## Getting started

Build with stable Rust and Cargo. Starting a session requires the River compositor with a separate window manager (package `river`) and the D-Bus session tools. Use River 0.5 for keyboard and pointing device configuration and layer-shell integration. [River project](https://isaacfreund.com/software/river/)

The panel and menus use Fontconfig and installed fonts. Launching apps or opening files uses `gio`. Display configuration uses `wlr-randr`, and the optional advanced display dialog opens `wdisplays` by default. KawaraWM picks an installed terminal such as `foot`. Install Xwayland to run X11 apps.

To try KawaraWM inside an existing Wayland or X11 desktop, run this from the repository root. The script builds and starts the release binary.

```sh
./scripts/start-desktop --nested
```

On a Wayland host, `WLR_WL_OUTPUTS=2 ./scripts/start-desktop --nested` creates two virtual outputs. Use the panels if the host desktop intercepts shortcuts. The nested session uses its own D-Bus session bus.

With River installed on the host, log in on a text console (TTY) and start it directly:

```sh
./scripts/start-desktop --native
```

### Installing and starting from the login screen

For a per-user installation, run these commands without administrator privileges.

```sh
./scripts/install
~/.local/bin/kawarawm-session
```

To add KawaraWM to the login screen, build as your user and install into `/usr/local`.

```sh
cargo build --release --locked
sudo ./scripts/install /usr/local
```

Choose **KawaraWM** on the login screen or run `kawarawm-session` from a TTY. Sessions started by the login screen read `PATH` from your login shell.

To remove the per-user installation, run `./scripts/install --uninstall`. To remove the system-wide installation, run `sudo ./scripts/install --uninstall /usr/local`.

### Arch-based systems (Arch Linux, CachyOS, EndeavourOS and others)

Install `river` from the official repositories. Run `river -version` to check the installed version. [Arch Linux River package](https://archlinux.org/packages/extra/x86_64/river/)

```sh
sudo pacman -S --needed git rust river foot fontconfig noto-fonts noto-fonts-cjk \
    glib2 dbus wlr-randr wdisplays python-gobject gtk4 xorg-xwayland
git clone https://github.com/backspec3/kawara-wm.git
cd kawara-wm
cargo build --release --locked
sudo ./scripts/install /usr/local
```

Log out and choose "KawaraWM" on the login screen. For screen locking, screenshots, screen sharing and admin password prompts, also install:

```sh
sudo pacman -S --needed hyprlock grim slurp xdg-desktop-portal-wlr xdg-desktop-portal-gtk polkit-gnome
```

To update, run `git pull`, then `cargo build --release --locked` and `sudo ./scripts/install /usr/local` again.

To manage the installation with pacman, run the build as a regular user from the directory containing the [PKGBUILD](packaging/arch/PKGBUILD). The `kawarawm-git` package builds from the default GitHub branch, installs into `/usr` and pulls in the portals and Xwayland.

```sh
cd packaging/arch
makepkg -si
```

To update, run `makepkg -si` there again. Remove it with `sudo pacman -R kawarawm-git`.

### Ubuntu-based systems (Ubuntu, Linux Mint, Pop!_OS and others)

Check for a River package with `apt-cache policy river`. If a compatible package is unavailable, follow River's instructions to install River 0.5 from source and check it with `river -version`. This example uses rustup to build KawaraWM. [River source and build instructions](https://codeberg.org/river/river) · [rustup](https://rustup.rs)

```sh
sudo apt install git build-essential curl foot fontconfig fonts-noto-core fonts-noto-cjk \
    libglib2.0-bin dbus wlr-randr wdisplays python3-gi python3-gi-cairo gir1.2-gtk-4.0 xwayland
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
. "$HOME/.cargo/env"
git clone https://github.com/backspec3/kawara-wm.git
cd kawara-wm
cargo build --release --locked
sudo ./scripts/install /usr/local
```

Install the optional tools with:

```sh
sudo apt install grim slurp xdg-desktop-portal-wlr xdg-desktop-portal-gtk policykit-1-gnome
```

For screen locking on Ubuntu 26.04 LTS and later, run `sudo apt install hyprlock`. [Ubuntu package details](https://packages.ubuntu.com/resolute/hyprlock)

To update, run `git pull`, then `cargo build --release --locked` and `sudo ./scripts/install /usr/local` again.

### Running nested on Bazzite

You can run River from a Distrobox container inside Bazzite's Wayland session. This Fedora 44 example includes the dependencies for the settings window. [Fedora River package](https://packages.fedoraproject.org/pkgs/river/river/)

```sh
distrobox create --name river-dev --image registry.fedoraproject.org/fedora:44
distrobox enter river-dev
sudo dnf install git cargo river foot fontconfig google-noto-sans-vf-fonts \
    glib2 dbus-daemon dbus-tools wlr-randr wdisplays python3-gobject gtk4
river -version
git clone https://github.com/backspec3/kawara-wm.git
cd kawara-wm
./scripts/start-desktop --nested
```

### Language and Japanese input

The panel, menus, notifications and settings window follow your locale and show in English or Japanese. App names follow your locale whether or not KawaraWM has a translation for it. See [Translations](#translations) for how the language is chosen and how to add one. To show Japanese text, install a Japanese font such as Noto Sans JP.

For Japanese input with Mozc in a Fedora container, install:

```sh
sudo dnf install glibc-langpack-ja google-noto-sans-jp-fonts fcitx5 fcitx5-mozc fcitx5-gtk3 fcitx5-gtk4 fcitx5-qt6 ptyxis
```

On Arch-based systems, install:

```sh
sudo pacman -S --needed noto-fonts-cjk fcitx5 fcitx5-mozc fcitx5-gtk fcitx5-qt
```

On Ubuntu-based systems, install:

```sh
sudo apt install fonts-noto-cjk fcitx5 fcitx5-mozc fcitx5-frontend-gtk3 fcitx5-frontend-gtk4 fcitx5-frontend-qt5
```

```sh
LC_ALL=ja_JP.UTF-8 KAWARAWM_IME=fcitx5 ./scripts/start-desktop --nested
```

When started this way, Fcitx 5 keeps its settings in `$XDG_CONFIG_HOME/kawarawm/ime/` (usually `~/.config/kawarawm/ime/`). Use the Fcitx 5 toggle, usually **Ctrl+Space**, to switch to Mozc in compatible apps. KawaraWM's app search reads the keyboard directly. [Fcitx setup guide](https://fcitx-im.org/wiki/Setup_Fcitx_5/en)

### Companion tools

Install these tools for the features you use.

| Feature | Tool |
| --- | --- |
| Screen lock | `hyprlock` (falls back to `waylock`, then `gtklock`, if unavailable) |
| Managing files (Super+E) | A file manager such as Nautilus, Dolphin, Thunar, Nemo or PCManFM-Qt. KawaraWM uses your default app for folders (`inode/directory` in `mimeapps.list`) and otherwise looks for an installed one |
| Screenshots | `grim`, plus `slurp` to select an area |
| Screen sharing and screenshots in apps | `xdg-desktop-portal-wlr` and `xdg-desktop-portal-gtk` |
| Administrator password prompts | a polkit agent such as `polkit-gnome` (started automatically) |
| Wi-Fi, Bluetooth and volume | `nmcli`, `bluetoothctl` and `wpctl` |
| Brightness keys | A supported backlight. KawaraWM uses `brightnessctl` if it cannot set the brightness directly |

At login, KawaraWM starts an installed password storage service (oo7 or gnome-keyring) and a polkit agent when needed. KawaraWM itself provides notifications and the tray.

## Controls

| Input | Action |
| --- | --- |
| **Apps** or Super+Space | Open the app launcher. Frequently and recently used apps come first. Type to filter, then click or press Enter |
| **>_** or Super+Enter | Open a terminal |
| Super+F1 | Open the list of active shortcuts, searchable by key or action |
| A window name on the panel | Focus that window. Middle-click closes it |
| Right-click a window name on the panel | Maximize or restore, float or tile, move to another project, close |
| Super+←→↑↓ | Focus the window in that direction, across displays |
| Super+Shift+←→↑↓ | Swap places with the window in that direction |
| Super+Shift+Enter | Move the focused window to the main position |
| Super+Tab, or the layout icon on the panel | Cycle grid → main and stack → one at a time |
| Super+Ctrl+← / → | Switch to main and stack, then narrow / widen the main window |
| Super+Shift+Space | Float or tile the focused window |
| Super+Alt+Tab | Cycle through the current project's windows |
| **1–9** on the panel or Super+Alt+1–9 | Switch every display to that project |
| Scroll down over the project numbers, or Super+Alt+↓ | Next project. Project 1 follows 9 |
| Scroll up over the project numbers, or Super+Alt+↑ | Previous project. Project 9 precedes 1 |
| Right-click a project number | Save, restore, or save and close |
| Super+Alt+S / O / X | Save / restore / save and close the visible project |
| Super+Alt+Shift+1–9 | Send the focused window and its dialogs to another project |
| Super+Alt+M | Send the focused window and its dialogs to the next display |
| Super+F | Maximize down to the panel. Press again to return to the tile or the previous size |
| Super+F11 | Toggle full screen |
| Grab a tiled window by its title bar or with Super+left-drag, and drop it | Swap places with the window under the pointer. Dropping on another display moves it there |
| Super+left-drag a floating window | Move the window. Drop it on another display to send it there |
| Left-drag a gap between tiles | In grid and main and stack, change the split between neighboring columns or between windows in a column |
| Super+Shift+left-drag | In grid and main and stack, move the shared tile boundary nearest the pointer. A tile with no shared edge becomes floating and can be resized. Floating windows can also be resized |
| Drag a title bar or window edge | Move or resize dialogs and floating windows |
| Super+Q, or Super+right-click a window | Ask the app to close the window |
| Super+E | Open the home folder in the file manager |
| Super+L | Lock the screen |
| Ctrl+Alt+Delete, or the power button at the right end of the panel | Open the power menu. Hibernate appears when available |
| The clock, or Super+N | Open the notification center to see history and access display settings, game mode and Android mode |
| The gear, or Super+, | Open KawaraWM Settings |
| Super+Shift+N | Dismiss all visible notifications |
| Super+V | Clipboard history |
| Print / Shift+Print / Alt+Print / Super+Shift+S | Capture the current display / a selection / the focused window / a selection |
| Volume and microphone mute keys | Change output volume or mute state and show the result on screen |
| Brightness keys | Change the screen brightness and show it on screen |
| Play, next, previous and stop keys | Control the playing media player |
| Super+Alt+N | Toggle night light |
| The gamepad icon on the panel, or Super+Alt+G | Start game mode (after confirming) or end it |
| The Android icon on the panel | Left-click to switch to the dedicated project or return. Right-click for **Open in a window** |
| Super+Alt+Space, or the layout indicator on the panel | Switch keyboard layouts (when two or more are set) |
| Super+Alt+R | Reload the configuration file |

`Super` is the Windows logo key. Key bindings can be changed in the configuration file. When an output is disconnected, its windows move to the remaining outputs.

When an Xwayland (X11) app or another client cannot move or resize from its title bar or edges, use Super+left-drag to move it and Super+Shift+left-drag to resize it.

With animations enabled, windows slide briefly when switching projects. Picking a number directly moves the shorter way around the ring of 1–9. Switching to or from a project with a fullscreen window is instant.

## Panel

- **Windows** lists the current project's windows by title and underlines the focused window.
- **Project numbers** with windows have a frame. A notification from an app in another project adds a mark under its project number.
- **Tray** supports StatusNotifierItem apps. It shows images supplied by the app or PNG and SVG icons from icon themes. If it cannot find an icon, it shows the app's initial. Left-click opens the app, right-click shows its menu, and middle-click runs its secondary action.
- **Battery** shows remaining charge and charging state when available. Click to open the power menu.
- **Clock** shows indicators for unread notifications and night light.

## Game mode

Start it from the gamepad icon, Super+Alt+G, or **Game mode** in the notification center. After you confirm, KawaraWM saves the windows it is about to close by project, then asks the successfully saved windows to close. By default, Steam, Steam games, Gamescope, Heroic and Lutris stay open. Waydroid stays open when Android integration is enabled.

Game mode moves you to the game project (9 by default). New windows float at their preferred size unless a window rule specifies otherwise. After ending game mode, reopen closed windows by right-clicking the project number and choosing **Restore saved project**.

`steam_rules` in `[game_mode]` is enabled by default. It moves Steam games (`steam_app_*`) to the game project and switches to it, and floats small Steam windows such as the friends list. Use `keep` for apps that stay open, `project` for the game project, and `output` and `app_ids` for the game display. Return to Linux from the dedicated Android view before starting game mode.

## Android mode

Open **Settings → Android** and choose the action for your setup.

| Waydroid status | Action |
| --- | --- |
| Missing | **Install Waydroid and add Android mode** installs Waydroid and its Android image after administrator authentication |
| Installed and needs an image | **Add Android mode** prepares the image |
| Ready | **Use existing Waydroid** enables integration |

Automatic setup is available on CachyOS and other Arch-based distributions, regular Fedora, and Debian or Ubuntu systems with Waydroid in a configured APT repository. On Ubuntu 22.04, 24.04 and 26.04 LTS, the installer can add the signed Waydroid repository after you confirm if APT cannot find a package. On Fedora Atomic and Bazzite, first set up Waydroid on the host. [Waydroid installation instructions](https://docs.waydro.id/usage/install-on-desktops) · [Bazzite Waydroid setup guide](https://docs.bazzite.gg/Installing_and_Managing_Software/Waydroid_Setup_Guide/)

Once setup is complete, the Android icon appears beside the gamepad on the panel.

- **Left-click** to show the Android home screen maximized on its dedicated project (8 by default). Click again to return to the project you were using. If Android was open as a regular window, it returns to the project where it was previously placed.
- **Right-click → Open in a window** to show the Android home screen alongside Linux apps in the active project. From the dedicated view, this moves the Android window back to your previous project. This action is also available under **Settings → Android**.
- To **move to another project**, right-click Waydroid’s task in the panel and choose the destination, or focus Waydroid and press **Super + Alt + Shift + 1–9**. If you send it from the dedicated view, it appears as a regular window in the destination project.
- To **move to another monitor**, use **Alt + left-drag** and release the window on the destination monitor. The dedicated view stays active, and maximized or fullscreen windows fit the destination monitor. If you release a maximized or fullscreen window on the same monitor, it returns to its original position and size. **Super + Alt + M** also sends the window to the next monitor. Use **Alt + Shift + left-drag** to resize a floating window.

Switching views keeps your Linux apps and Android session running. Toggle the dedicated view from the notification center or assign a shortcut such as `"Super+Alt+A" = "android-mode"` under `[bindings]`. Change the dedicated project number in **Settings → Android**.

Automatic setup selects **Include Google Play Store** and, when the Linux locale is available, **Use the Linux display language**. Choose **Open Android language settings** to change the language later. Install apps from the Play Store or choose **Install APK…** while Android is running.

To switch from an existing standard image, stop Android, choose **Switch to an image with Google Play…**, then select **Android with Google Apps** in Waydroid's setup window. Back up any important Android data before changing the image. The settings page links to the instructions for Play Protect certification. [Waydroid's Play Protect certification instructions](https://docs.waydro.id/faq/google-play-certification)

Setup checks Android's IPv4 address, DNS resolution and external HTTPS after the first boot. Use **Check Android connectivity** to repeat the check. When Linux can reach the test endpoint and Android cannot, **Set up Waydroid firewall rules…** is available on hosts using UFW or firewalld. Review and confirm the rules to save them and run the check again. [Waydroid networking help](https://docs.waydro.id/debugging/networking-issues)

Choose **Stop Android** to end the session. **Disable KawaraWM integration** hides the Android controls on the panel and in the notification center and keeps your Waydroid apps and data. The Android page reports when Waydroid is running on another desktop.

On Bazzite with Distrobox, the host needs access to the nested River Wayland socket. Connectivity checks and firewall setup are available in supported sessions running directly on the Linux host. [Android mode design](docs/android-mode.md)

## Notifications

KawaraWM is the notification server (`org.freedesktop.Notifications`) and shows up to four notifications in the top-right corner. Click a notification to run its default action when present, or click × to close it. Critical notifications have no automatic timeout.

The notification center keeps up to 50 history entries and lets you clear them. **Do not disturb** sends new ordinary notifications to history without a pop-up. Critical notices and on-screen feedback such as volume changes can still appear.

Toggle night light in the notification center or with Super+Alt+N. Configure the schedule with `enabled`, `start` and `end` under `[night_light]`, and choose its color temperature with `temperature`. Night light uses River's gamma control protocol.

## Screen lock and power

KawaraWM uses hyprlock by default and generates its configuration with a blurred, dimmed copy of the wallpaper. For your own hyprlock configuration, set `lock = "hyprlock"` under `[commands]`. Remove the `lock` entry to use the generated lock screen. [hyprlock configuration reference](https://wiki.hypr.land/hypr-ecosystem/user/hyprlock/)

- By default, the screen locks after five minutes without input and turns off after ten. Set the times in seconds under `[idle]`, with `0` to disable either timer. The timers are paused while a fullscreen window is visible or an app inhibits them through `org.freedesktop.ScreenSaver`.
- By default, logind also triggers locking before suspend. You can lock the session with `loginctl lock-session`.
- The power menu asks for confirmation before logout, restart or shutdown. Logout uses River's session exit feature. System power actions such as suspend require logind.

## Clipboard history

Up to 50 copied texts are kept in memory. Super+V opens the list, where you can copy an entry again or choose **Clear history**. The history skips text that a password manager marks as secret. This feature uses River's `ext-data-control-v1` protocol.

## Screenshots

Print captures the display under the pointer. If that display is unavailable, KawaraWM uses the focused window's display or the default display. Use Shift+Print or Super+Shift+S for a selection, or Alt+Print for the focused window's area.

Images are saved as PNGs in the `Screenshots` folder under `XDG_PICTURES_DIR` (usually `~/Pictures/Screenshots`). Change the folder with `screenshot_dir` in `[commands]`. The image is also copied when clipboard integration is available. Click the notification to open the saved image.

## Web apps (PWA)

When you install a web app in Chrome or a Chromium-based browser and the browser adds it to the app list, it shows in KawaraWM's launcher (**Super+Space**) with its name and icon. A web app's row shows its browser profile and the projects it is open in.

- **Enter or left-click** brings forward the same web app in the visible project. If it has no window there, KawaraWM asks the registered browser to start it.
- **Shift+Enter or right-click** brings forward the same web app from another project. When it is open in several projects, the window brought forward most recently is used.
- **Saving and restoring projects** tells installed web apps and browser profiles apart, and starts missing windows from the same registration.

Web apps installed by Flatpak browsers show up once the browser registers them with the desktop. The launcher also searches user and system Flatpak export directories. For browser-side registration, see the [Flextop documentation](https://github.com/refi64/flextop#readme).

Reusing windows and restoring their places requires the browser to open web apps in their own windows. With older window identifiers, the profile can still be told when only one registration of that web app exists.

## Project sessions

Right-click a project number and choose **Save layout** to save its apps, tile order, displays, maximized and full-screen states, and last focus. **Save and close windows** asks the apps to close their windows only after saving succeeds. Each app handles unsaved work itself.

Tile splits adjusted by dragging are kept per project, display, layout and number of tiles. **Save layout** carries them over to the next restore as well.

**Restore saved project** reuses open windows of the same apps and starts the apps whose windows are missing. This works after restarting KawaraWM too. If a saved display is no longer connected, its windows are tiled on a connected one.

Sessions are saved in `$XDG_STATE_HOME/kawarawm/project-N.json`, or `~/.local/state/kawarawm/` when that is unset. The file records app identities and placement. Reopening files and tabs depends on each app's own session restore. Windows that could not be identified or launched are reported in the restore result.

### Automatic saving and restoring at login

Window placement across all projects is saved automatically 30 seconds after windows open, close or move. Changes in that interval are saved together. Choosing log out, restart or shut down from the power menu also saves the current placement. The automatic snapshot is written to `$XDG_STATE_HOME/kawarawm/autosave.json`, separately from projects saved with **Save layout**.

To enable login restore, choose **Settings → Session → Open the previous windows at login** or set `restore_on_login = true` under `[session]`. It is off by default. KawaraWM restores projects that had windows in sequence, then returns to the project you last displayed. Waydroid windows are excluded from automatic saves when Android integration is enabled. For restoring windows already held by River, see [Logs and crash recovery](#logs-and-crash-recovery).

## Quick settings

- **Wi-Fi** uses NetworkManager's `nmcli` to turn Wi-Fi on and off, rescan and connect. A new secured network asks for its password in a terminal. Use `nm-connection-editor` for advanced settings.
- **Bluetooth** uses BlueZ's `bluetoothctl` to turn Bluetooth on and off and to connect and disconnect paired devices. Pair new devices with Blueman's `blueman-manager`.
- **Volume** uses WirePlumber's `wpctl` to set the default output, adjust its volume and mute it. The slider also responds to the left and right keys. Use **Settings → Sound** for input devices and `pavucontrol` for per-app volume.

The settings apps can be installed separately. When running from Distrobox, install the commands inside the container too, and start it with access to the host's system D-Bus and PipeWire.

## Settings

The gear on the panel or **Super+,** opens **KawaraWM Settings**. Right-click the desktop and choose **Change wallpaper…** to open the wallpaper page directly. Settings requires Python 3, PyGObject and GTK 4. The display preview uses PyGObject's Cairo bindings. [Ubuntu Cairo bindings package](https://packages.ubuntu.com/noble/python3-gi-cairo)

- **Wallpaper** lets you choose a PNG, JPEG or the built-in wallpaper, select its placement and preview it on the desktop. **Apply** saves it. Dark and light colors take effect and are saved as soon as you select them.
- **Display** also opens via **Display settings…** in the notification center. Arrange displays in the preview and change resolution, refresh rate, scale, rotation, position and whether each one is on. **Apply** saves changes to `[[output]]` and runs `wlr-randr`. After changing the display layout, press **Keep** within 15 seconds to retain it. **Advanced display settings…** opens `display_settings` from `[commands]` (`wdisplays` by default).
  - **Primary display** is the default for new windows. **Automatic** usually uses the display under the pointer. **Game display** applies with game mode on or off, to app IDs matching `app_ids` in `[game_mode]` (`steam_app_*` and `gamescope*` by default). If the game display is unavailable, normal placement applies. A matching `[[rule]]` with an `output` takes precedence.
- **Font** lets you select the panel and launcher typeface and preview Japanese text.
- **Sound** applies changes to input and output devices, volume and mute immediately. The advanced controls open `pavucontrol`.
- **Keyboard** lets you edit layouts, variants, options, Num Lock and key repeat. Input device settings require a River 0.5 release that supports them. Edit touchpad and mouse settings in TOML.
- **Session** controls window restore at login.
- **Android** lets you set up or link Waydroid, choose its dedicated project, and start or stop it.
- **Shortcuts** opens directly with Super+F1. Search active keys and actions, then edit and press **Apply** to save changes. This page works with River 0.4 as well.

The configuration file is `$XDG_CONFIG_HOME/kawarawm/config.toml` (usually `~/.config/kawarawm/config.toml`). **Edit configuration…** in the notification center opens it and creates a commented example if needed. The example is also in [data/config.toml](data/config.toml). Changes apply on save, and Super+Alt+R reloads the file manually. If the file is invalid, an automatic reload keeps the active settings. At startup or on a manual reload, KawaraWM uses defaults and reports the error.

These are the main configuration sections.

| Section | Contents |
| --- | --- |
| `autostart` | Commands to start at login. XDG autostart such as `~/.config/autostart` is supported as well |
| `[general]` | Terminal, file manager, animations, default layout, gaps between windows, main width, 12-hour clock, default bindings and XDG autostart |
| `[appearance]` | Colors (`theme = "dark"` or `"light"`), font, wallpaper (PNG or JPEG) and how it is shown, border width and color, cursor theme |
| `[keyboard]` | Layouts (multiple layouts such as `"jp,us"`), variant, model, options, key repeat and Num Lock. With no keymap settings, KawaraWM reads `XKB_DEFAULT_*` or the system keymap |
| `[touchpad]`, `[mouse]` | Tap, natural scrolling, disable while typing, acceleration, click method, scroll speed |
| `[idle]` | Seconds until locking and until the screen turns off, locking before suspend |
| `[night_light]` | Night light hours and color temperature |
| `[display]` | The primary display (`primary`) |
| `[game_mode]` | The game project, game display (`output`), matching app IDs (`app_ids`), windows game mode keeps open, Steam rules |
| `[android_mode]` | Waydroid integration and the Android project |
| `[session]` | Whether the previous session's windows open again at login (`restore_on_login`) |
| `[commands]` | Lock, polkit agent, display settings, screenshot folder, backlight |
| `[bindings]` | Key bindings such as `"Super+B" = "spawn firefox"` or `"Super+D" = "files ~/Downloads"`. Use `"none"` to disable a binding |
| `[[rule]]` | Per-window rules. Match by `app_id` and `title` (`*` works as a wildcard) and set the project, display, floating, maximized, full screen or size |
| `[[output]]` | Whether a display is on, its resolution, scale, position and rotation, applied with `wlr-randr`. The Display settings page edits these too |

Use `KAWARAWM_CONFIG` to override the configuration path. `KAWARAWM_TERMINAL`, `KAWARAWM_FILE_MANAGER` and `KAWARAWM_FONT` override their corresponding settings, and `KAWARAWM_ANIMATIONS=0` disables animations.

## Logs and crash recovery

The log is written to `$XDG_STATE_HOME/kawarawm/kawarawm.log` (usually `~/.local/state/kawarawm/kawarawm.log`). On rotation, the previous log moves to `kawarawm.log.old`. Set `KAWARAWM_LOG` to another path or to `stderr`, the default for nested sessions.

If KawaraWM crashes, the start script restarts it. River keeps windows open and KawaraWM restores their saved projects, displays, tile order and floating geometry. The script ends the session after three consecutive runs that fail less than 15 seconds after starting.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
./scripts/smoke-test        # start River headless and check tiling, notifications, the tray and restarts
KAWARAWM_PREVIEW_DIR=/tmp/previews cargo test render_previews -- --ignored   # draw the panel and menus as PNG files
```

`smoke-test` needs River and `dbus-run-session`. With `foot` it also checks tiling and rules, and with `gdbus` it checks D-Bus services. CI also checks the settings app's Python syntax and the translation template. Set `KAWARAWM_DEBUG=1` to log layout changes or `KAWARAWM_PREVIEW_THEME=light` to render previews in the light theme. [CI configuration](.github/workflows/ci.yml)

## Translations

The language follows gettext priority. KawaraWM checks `LANGUAGE` first (a colon-separated list such as `ja:en`), then `LC_ALL`, `LC_MESSAGES` and `LANG`. Without a `pt_BR` translation KawaraWM looks for `pt`, then falls back to English. The `C` locale uses English.

Translations are gettext PO files in [po/](po/), built into KawaraWM. In the source, English text is written as `tr("…")`, and text with values as `tr!("{count} windows", count = n)`.

To add a language, follow these steps.

1. Create `po/de.po` with `scripts/update-translations --init de` (`de` is the language code; use `pt_BR` for a regional variant).
2. Fill in each `msgstr` in `po/de.po`. Keep names such as `{count}` as they are. The word order may change. Lines starting with `#.` are notes for translators.
3. Add `("de", include_str!("../po/de.po"))` to `CATALOGS` in [src/locale.rs](src/locale.rs).
4. Run `cargo test` to check the translation for wrong names.

After changing or adding text, run `scripts/update-translations`. It updates the template [po/kawarawm.pot](po/kawarawm.pot) and every language's PO file, adding untranslated text with an empty translation. Tests fail when a Japanese translation is missing. Untranslated text shows in English. Plural forms are not supported. Text is drawn left to right without shaping, so right-to-left languages such as Arabic, and scripts that need glyph shaping, do not display correctly.

## Protocols

KawaraWM requires River's `river-window-management-v1` and `river-xkb-bindings-v1`. It enables River 0.5 layer-shell integration and input device settings when the corresponding protocols are available. The bundled XML retains its upstream MIT license notices. [Bundled protocol XML](protocol/) · [River protocol information](https://isaacfreund.com/software/river/)

## License

[MIT License](LICENSE). The bundled River protocol XML files are under the MIT license stated in each file.
