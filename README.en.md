# KawaraWM

English | [日本語](README.md)

> **KawaraWM is in early development (alpha).** Settings and behavior may change without notice. It is developed on Bazzite (Fedora-based), and the steps for Arch-based and Ubuntu-based systems have not been tried on real machines yet. Please report bugs and mistakes in the steps as [issues](https://github.com/backspec3/kawara-wm/issues). Support and compatibility between versions are not guaranteed. I work a full-time job and develop KawaraWM in my spare time, so replies to issues and fixes may take a while.

KawaraWM is a tiling window manager for River 0.4 and 0.5, written in Rust. It draws a wallpaper and a panel on every display. The panel holds the app launcher, a terminal button, project numbers, the windows that are open, a tray, quick settings, battery, a clock and a power button.

Every display shows the same project, starting with project 1. Ordinary windows are tiled per project and display in the order they open, as a grid, as a main window with a stack, or one at a time. Opening and closing windows, or sending them to another project or display, tiles them again.

Dialogs open over their parent window, on the same project and display. Apps keep running when you switch projects, and switching back restores that project's windows and focus.

## Getting started

Building needs Rust and Cargo. Running needs River, the D-Bus session tools, Fontconfig with fonts, `gio` to launch apps, and `wlr-randr` and `wdisplays` for display settings. KawaraWM picks an installed terminal such as `foot`. Install Xwayland to run X11 apps too.

To start inside your current Wayland desktop, run this from the project root. The first run makes a release build.

```sh
./scripts/start-desktop --nested
```

`WLR_WL_OUTPUTS=2 ./scripts/start-desktop --nested` creates two virtual outputs. When the host desktop takes the shortcuts in a nested session, the panel buttons still work.

With River installed on the host, log in on a text console (TTY) and start it directly:

```sh
./scripts/start-desktop --native
```

### Installing and starting from the login screen

```sh
./scripts/install                 # install into ~/.local (no root needed)
sudo ./scripts/install /usr/local # add "KawaraWM" to login screens such as GDM and SDDM
./scripts/install --uninstall     # remove
```

Before installing into `/usr/local`, run `cargo build --release --locked` as your own user. Once installed, `kawarawm-session` also starts it from a TTY. Sessions started from a login screen read `PATH` from your login shell, so apps in `~/.local/bin` or Homebrew start as well.

### Arch-based systems (Arch Linux, CachyOS, EndeavourOS and others)

River 0.5 is in the official repositories (extra). Install the packages, build as your own user, then install:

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

You can also install it as a pacman package. The PKGBUILD in `packaging/arch` builds the latest `main` from GitHub into `/usr`, and pulls in the portals and Xwayland:

```sh
cd packaging/arch
makepkg -si
```

To update, run `makepkg -si` there again. Remove it with `sudo pacman -R kawarawm-git`.

### Ubuntu-based systems (Ubuntu, Linux Mint, Pop!_OS and others)

Ubuntu's official archive has no River. Build River 0.5 from source following [River's repository](https://codeberg.org/river/river), and check it with `river -version`. The archive's `cargo` can be too old, so install Rust with [rustup](https://rustup.rs).

```sh
sudo apt install git build-essential curl foot fontconfig fonts-noto-core fonts-noto-cjk \
    libglib2.0-bin dbus wlr-randr wdisplays python3-gi gir1.2-gtk-4.0 xwayland
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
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

Without River on the host, you can use Distrobox from Bazzite's Wayland session. This example uses a Fedora 44 container:

```sh
distrobox create --name river-dev --image registry.fedoraproject.org/fedora:44
distrobox enter river-dev
sudo dnf install cargo rustfmt river foot fontconfig google-noto-sans-vf-fonts glib2 dbus-daemon dbus-tools wlr-randr wdisplays
river -version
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

Fcitx 5 keeps its settings in `$XDG_CONFIG_HOME/kawarawm/ime/`, or `~/.config` when `XDG_CONFIG_HOME` is unset. Turn Mozc on with **Ctrl+Space** to type Japanese in supporting apps and in the Ptyxis terminal. KawaraWM's own app search takes characters straight from the keyboard.

### Companion tools

Install these only for the features you want. When one is missing, KawaraWM says so when you use the feature.

| Feature | Tool |
| --- | --- |
| Screen lock | `hyprlock` (falls back to `waylock`, then `gtklock`, if unavailable) |
| Managing files (Super+E) | A file manager such as Nautilus, Dolphin, Thunar, Nemo or PCManFM-Qt. KawaraWM uses your default app for folders (`inode/directory` in `mimeapps.list`) and otherwise looks for an installed one |
| Screenshots | `grim`, plus `slurp` to select an area |
| Screen sharing and screenshots in apps | `xdg-desktop-portal-wlr` and `xdg-desktop-portal-gtk` |
| Administrator password prompts | a polkit agent such as `polkit-gnome` (started automatically) |
| Wi-Fi, Bluetooth and volume | `nmcli`, `bluetoothctl` and `wpctl` |

KawaraWM handles notifications, the tray, clipboard history, night light, locking and screen blanking when idle, and keyboard and touchpad settings itself. At login it also starts a password storage service (oo7 or gnome-keyring) and a polkit agent.

## Controls

| Input | Action |
| --- | --- |
| **Apps** or Super+Space | Open the app launcher. Frequently and recently used apps come first. Type to filter; click or press Enter to start one |
| **>_** or Super+Enter | Open a terminal |
| Super+F1 | Open the list of active shortcuts, searchable by key or action |
| A window name on the panel | Focus that window. Middle-click closes it |
| Right-click a window name on the panel | Maximize or restore, float or tile, move to another project, close |
| Super+←→↑↓ | Focus the window in that direction, across displays |
| Super+Shift+←→↑↓ | Swap places with the window in that direction |
| Super+Shift+Enter | Move the focused window to the main position |
| Super+Tab, or the layout icon on the panel | Cycle grid → main and stack → one at a time |
| Super+Ctrl+← / → | Narrow / widen the main window |
| Super+Shift+Space | Float or tile the focused window |
| Super+Alt+Tab | Cycle through the current project's windows |
| **1–9** on the panel or Super+Alt+1–9 | Switch every display to that project |
| Scroll down over the project numbers, or Super+Alt+↓ | Next project; 1 follows 9 |
| Scroll up over the project numbers, or Super+Alt+↑ | Previous project; 9 precedes 1 |
| Right-click a project number | Save, restore, or save and close |
| Super+Alt+S / O / X | Save / restore / save and close the visible project |
| Super+Alt+Shift+1–9 | Send the focused window and its dialogs to another project |
| Super+Alt+M | Send the focused window and its dialogs to the next display |
| Super+F | Maximize down to the panel. Press again to return to the tile or the previous size |
| Super+F11 | Toggle full screen |
| Grab a tiled window by its title bar or with Super+left-drag, and drop it | Swap places with the window under the pointer. Dropping on another display moves it there |
| Super+left-drag a floating window | Move the window |
| Left-drag a gap between tiles | In grid and main and stack, change the split between neighboring columns or between windows in a column |
| Super+Shift+left-drag | In grid and main and stack, move the tile boundary nearest the pointer. On a floating window, resize it |
| Drag a title bar or window edge | Move or resize dialogs and floating windows |
| Super+Q, or Super+right-click a window | Ask the app to close the window |
| Super+E | Open the home folder in the file manager |
| Super+L | Lock the screen |
| Ctrl+Alt+Delete, or the power button at the right end of the panel | Power menu (lock, log out, suspend, restart, shut down) |
| The clock, or Super+N | Notification center (history, Do not disturb, night light, display settings, configuration file) |
| Super+Shift+N | Dismiss all visible notifications |
| Super+V | Clipboard history |
| Print / Shift+Print / Alt+Print / Super+Shift+S | Screenshot of the whole screen / an area / the focused window / an area |
| Volume and microphone mute keys | Change the volume and show it on screen |
| Brightness keys | Change the screen brightness and show it on screen |
| Play, next, previous and stop keys | Control the playing media player |
| Super+Alt+N | Toggle night light |
| The gamepad icon on the panel, or Super+Alt+G | Start game mode (after confirming) or end it |
| The Android icon on the panel | Left-click to switch to the dedicated project or return. Right-click for **Open in a window** |
| Super+Alt+Space, or the layout indicator on the panel | Switch keyboard layouts (when two or more are set) |
| Super+Alt+R | Reload the configuration file |

`Super` is the Windows logo key. Key bindings can be changed in the configuration file. When an output is disconnected, its windows move to the remaining outputs.

Apps that run through XWayland (X11), such as Electron apps inside distrobox, do not move when you drag their title bar or edges, because River does not accept move and resize requests from them. Move them with Super+left-drag and resize them with Super+Shift+left-drag.

Switching projects slides the windows briefly as the two projects trade places. Picking a number directly moves the shorter way around the ring of 1–9. Switching to or from a project with a full-screen window is instant.

## Panel

- **Windows**: the windows of the visible project, by title. The focused window is underlined.
- **Project numbers**: projects with windows have a frame. A notification from an app in another project puts a mark under its number.
- **Tray**: icons of apps that support StatusNotifierItem (`nm-applet --indicator`, Steam, Discord and others). Left-click opens the app, right-click shows its menu, middle-click runs its secondary action. Only PNG icons are drawn; apps with only SVG icons show their initial.
- **Battery**: on laptops, the charge and whether it is charging. Clicking opens the power menu.
- **Clock**: a dot means unread notifications; an orange dot means night light is on.

## Game mode

Start it from the gamepad icon on the panel, Super+Alt+G, or **Game mode** in the notification center. After you confirm, every project with windows other than Steam, games and game launchers (Heroic, Lutris) is saved and its apps are asked to quit. Each app handles unsaved documents itself. Then the game project (9 by default) is shown. While game mode is on, new windows are not tiled: they open floating at the size the app chooses, because some games fail to start at a tile's size.

Ending game mode leaves the closed projects closed. Reopen one when you need it by right-clicking its number and choosing **Restore saved project**.

Steam game windows (`steam_app_*`) go to the game project even outside game mode, and KawaraWM switches to it. Steam's small windows, such as the friends list and settings, open floating. The windows to keep and the game project are set in `[game_mode]` in the configuration file.

## Android mode

Open **Settings → Android** and choose **Install Waydroid and add Android mode** to install both Waydroid and the Android image after administrator authentication. This is available on CachyOS and other Arch-based distributions, regular Fedora, and Debian or Ubuntu systems with Waydroid available in a configured repository. On **Ubuntu 22.04, 24.04 and 26.04 LTS**, the installer can add the signed Waydroid repository after confirmation if APT cannot find a package. Choose **Use existing Waydroid** to link an initialized installation. On Fedora Atomic and Bazzite, set up Waydroid on the Linux host. [Waydroid installation instructions](https://docs.waydro.id/usage/install-on-desktops)

Once setup is complete, the Android icon appears beside the gamepad on the panel.

- **Left-click** to show the Android home screen on its dedicated project (8 by default). Click again to return to the project you were using. If Android was open as a regular window, it returns to the project where it was previously placed.
- **Right-click → Open in a window** to show the Android home screen alongside Linux apps in the active project. From the dedicated view, this moves the Android window back to your previous project. This action is also available under **Settings → Android**.
- To **move to another project**, right-click Waydroid’s task in the panel and choose the destination, or focus Waydroid and press **Super + Alt + Shift + 1–9**. If you send it from the dedicated view, it appears as a regular window in the destination project.
- To **move to another monitor**, use **Alt + left-drag** and release the window on the destination monitor. The dedicated view stays active, and maximized or fullscreen windows fit the destination monitor. If you release a maximized or fullscreen window on the same monitor, it returns to its original position and size. **Super + Alt + M** also sends the window to the next monitor. Use **Alt + Shift + left-drag** to resize a floating window.

Switching views keeps your Linux apps and Android session running. You can also toggle the dedicated view from the notification center or assign a shortcut such as `"Super+Alt+A" = "android-mode"` under `[bindings]`. The Android settings page can stop Android or disable KawaraWM integration.

Initial setup selects **Include Google Play Store** and, when the Linux locale is available, **Use the Linux display language**. Choose **Open Android language settings** to change the language later. Install apps from the Android **Play Store** or select a local package in **Settings → Android → Install APK…** while Android is running. To change an existing standard image, stop Android, choose **Switch to an image with Google Play…**, then select **Android with Google Apps** in Waydroid's setup window. The settings page links to the official instructions if Google Play asks you to certify the device. [Waydroid's Play Protect certification instructions](https://docs.waydro.id/faq/google-play-certification)

Setup checks Android's IPv4 address, DNS resolution and external HTTPS after the first boot. Use **Check Android connectivity** to repeat the check. When Linux can reach the test endpoint and Android cannot, **Set up Waydroid firewall rules…** is available on hosts using UFW or firewalld. Review and confirm the rules to save them and run the check again. [Waydroid networking help](https://docs.waydro.id/debugging/networking-issues)

A nested River session on Bazzite with Distrobox requires the host to be able to connect to River's Wayland socket. See the [Android mode design](docs/android-mode.md) for platform details.

## Notifications

KawaraWM is the notification server (`org.freedesktop.Notifications`) and shows notifications at the top right of the screen. Clicking one runs the app's default action, and × closes it. Notifications with buttons show them. Critical notifications stay until dismissed.

With **Do not disturb** on in the notification center, only critical notifications are shown; the rest go straight to the history.

## Screen lock and power

KawaraWM uses hyprlock by default and generates its configuration with a blurred, dimmed copy of the wallpaper. To use your own hyprlock configuration, set `lock = "hyprlock"` under `[commands]` in the KawaraWM configuration. If you set a lock command previously, remove that line to use the new default. [hyprlock configuration reference](https://wiki.hypr.land/hypr-ecosystem/user/hyprlock/)

- After a period without input the screen locks, and after a further period it turns off. Neither happens while a window is full screen or while an app inhibits it through `org.freedesktop.ScreenSaver`.
- The screen locks before suspend (through logind). `loginctl lock-session` also locks it.
- Log out, restart and shut down in the power menu ask for confirmation first.

## Clipboard history

Up to 50 copied texts are kept. Super+V opens the list, and choosing one copies it again. Text that a password manager marks as secret is not recorded. The history lives only in memory and is gone after you log out.

Screenshots are saved in `~/Pictures/Screenshots` (following `XDG_PICTURES_DIR`) and copied to the clipboard as an image. Clicking the notification opens the image.

## Web apps (PWA)

When you install a web app in Chrome or a Chromium-based browser and the browser adds it to the app list, it shows in KawaraWM's launcher (**Super+Space**) with its name and icon. A web app's row shows its browser profile and the projects it is open in.

- **Enter or left-click** brings forward the same web app in the visible project. If it has no window there, KawaraWM asks the registered browser to start it.
- **Shift+Enter or right-click** brings forward the same web app from another project. When it is open in several projects, the window brought forward most recently is used.
- **Saving and restoring projects** tells installed web apps and browser profiles apart, and starts missing windows from the same registration.

Flatpak browsers show up too once they finish registering the app with the desktop. If the Chrome package asks for permissions at that point, they are for `~/.local/share/applications` and `~/.local/share/icons`. See the [Flextop documentation](https://github.com/refi64/flextop#readme).

Reusing windows and restoring their places requires the browser to open web apps in their own windows. With older window identifiers, the profile can still be told when only one registration of that web app exists.

## Project sessions

Right-click a project number and choose **Save layout** to save its apps, tile order, displays, maximized and full-screen states, and last focus. **Save and close windows** asks the apps to close their windows only after saving succeeds. Each app handles unsaved work itself.

Tile splits adjusted by dragging are kept per project, display, layout and number of tiles. **Save layout** carries them over to the next restore as well.

**Restore saved project** reuses open windows of the same apps and starts the apps whose windows are missing. This works after restarting KawaraWM too. If a saved display is no longer connected, its windows are tiled on a connected one.

Sessions are saved in `$XDG_STATE_HOME/kawarawm/project-N.json`, or `~/.local/state/kawarawm/` when that is unset. Apps without a window identity or launch command, and apps that ignore requests for several windows, are listed as not restored. Files, browser tabs and commands inside terminals depend on each app's own session restore.

### Automatic saving and restoring at login

The placement of every project is saved automatically 30 seconds after windows open, close or move, with the changes in between saved together; nothing runs while windows stay as they are. It is also saved when you choose log out, restart or power off in the panel's power menu. It is written to `$XDG_STATE_HOME/kawarawm/autosave.json`, a separate file from the projects saved with **Save layout**.

With `restore_on_login = true` in `[session]` of the configuration file, the previous session's windows open again at login. Projects that had windows are restored one after another, then the project shown last is shown again. By default nothing is restored. The **Session** page of the settings window switches this too. When KawaraWM restarts after a crash, it puts windows back regardless of this setting.

## Quick settings

- **Wi-Fi** uses NetworkManager's `nmcli` to turn Wi-Fi on and off, rescan and connect. A new secured network asks for its password in a terminal. Use `nm-connection-editor` for advanced settings.
- **Bluetooth** uses BlueZ's `bluetoothctl` to turn Bluetooth on and off and to connect and disconnect paired devices. Pair new devices with Blueman's `blueman-manager`.
- **Volume** uses WirePlumber's `wpctl` for the volume slider, mute and the default output. The slider also responds to the left and right keys. Adjust per-app volume with `pavucontrol`.

The settings apps can be installed separately. When running from Distrobox, install the commands inside the container too, and start it with access to the host's system D-Bus and PipeWire.

## Settings

The gear on the panel or **Super+,** opens **KawaraWM Settings**. Right-clicking the desktop and choosing **Change wallpaper…** opens the wallpaper page directly. The settings window needs Python 3, PyGObject and GTK 4.

- **Wallpaper**: choose a PNG or JPEG and how it is shown, and preview it on the desktop. **Apply** saves it; a preview alone is undone when the window closes. The page also chooses dark or light colors for the panel and menus.
- **Display**: also opens from **Display settings…** in the notification center. Drag the connected displays in the preview to arrange them, and change resolution and refresh rate, scale, rotation, position, and whether each display is on. **Apply** saves them to `[[output]]` in the configuration and applies every display at once with `wlr-randr`. Unless you press **Keep** within 15 seconds, the previous settings come back. **Advanced display settings…** opens `display_settings` from `[commands]` (`wdisplays` by default).
  - **Primary display** is the default for new windows. **Game display** applies with game mode on or off. It matches `steam_app_*` and `gamescope*` windows by default. Add other games to `app_ids` in `[game_mode]`. **Automatic** and unavailable displays fall back to normal window placement. A matching `[[rule]]` with an `output` takes precedence.
- **Font**: pick the typeface for the panel and launcher from the installed fonts. The preview shows Japanese as well.
- **Sound**: changes to the output and input devices, volume and mute take effect immediately. **Open detailed sound settings…** opens `pavucontrol`.
- **Keyboard**: edit layouts, Num Lock and key repeat. Input device settings need a River 0.5 release that supports them.
- **Shortcuts**: Super+F1 opens this page directly. Browse and search the active keys and actions, edit keys, and press **Apply** to save them to the configuration. Works with River 0.4 too.

The configuration file is `$XDG_CONFIG_HOME/kawarawm/config.toml` (usually `~/.config/kawarawm/config.toml`). **Edit configuration…** in the notification center creates a commented example and opens it. The example is also in [data/config.toml](data/config.toml). Changes apply when you save the file; Super+Alt+R also reloads it. If the file has a mistake, a notification tells you. When it is read on save, the settings in use stay until you fix it; when it is read with Super+Alt+R or at login, KawaraWM runs with defaults.

Main sections:

| Section | Contents |
| --- | --- |
| `autostart` | Commands to start at login. XDG autostart such as `~/.config/autostart` is supported as well |
| `[general]` | Terminal, file manager, animations, default layout, gaps between windows, main width, 12-hour clock |
| `[appearance]` | Colors (`theme = "dark"` or `"light"`), font, wallpaper (PNG or JPEG) and how it is shown, border width and color, cursor theme |
| `[keyboard]` | Layouts (several, such as `"jp,us"`), options, key repeat, Num Lock. Without a layout, the system layout (set with `localectl`) is used |
| `[touchpad]`, `[mouse]` | Tap, natural scrolling, disable while typing, acceleration, click method, scroll speed |
| `[idle]` | Seconds until locking and until the screen turns off, locking before suspend |
| `[night_light]` | Night light hours and color temperature |
| `[display]` | The primary display (`primary`) |
| `[game_mode]` | The game project, game display (`output`), matching app IDs (`app_ids`), windows game mode keeps open, Steam rules |
| `[android_mode]` | Waydroid integration and the Android project |
| `[session]` | Whether the previous session's windows open again at login (`restore_on_login`) |
| `[commands]` | Lock, polkit agent, display settings, screenshot folder, backlight |
| `[bindings]` | Key bindings, such as `"Super+B" = "spawn firefox"` or `"Super+D" = "files ~/Downloads"`; `"none"` disables a key |
| `[[rule]]` | Per-window rules. Match by `app_id` and `title` (`*` works as a wildcard) and set the project, display, floating, maximized, full screen or size |
| `[[output]]` | Whether a display is on, its resolution, scale, position and rotation, applied with `wlr-randr`. The Display settings page edits these too |

The environment variables `KAWARAWM_TERMINAL`, `KAWARAWM_FILE_MANAGER`, `KAWARAWM_FONT` and `KAWARAWM_ANIMATIONS=0` take precedence over the configuration file.

## Logs and crash recovery

The log is written to `$XDG_STATE_HOME/kawarawm/kawarawm.log` (usually `~/.local/state/kawarawm/kawarawm.log`) and moves to `kawarawm.log.old` when it grows large. Nested sessions log to the terminal.

If KawaraWM crashes, the start script restarts it right away. River keeps the windows meanwhile, so apps stay open. The restarted KawaraWM puts every window back on its project and display, in its tile order, and returns floating windows to their positions. Three crashes within 15 seconds end the session.

## Development

```sh
cargo test                  # unit tests
./scripts/smoke-test        # start River headless and check tiling, notifications, the tray and restarts
KAWARAWM_PREVIEW_DIR=/tmp/previews cargo test render_previews -- --ignored   # draw the panel and menus as PNG files
```

`smoke-test` needs River. With `foot` it also checks tiling and rules, and with `gdbus` the D-Bus services. Starting with `KAWARAWM_DEBUG=1` logs changes to the window layout. Add `KAWARAWM_PREVIEW_THEME=light` to draw them in the light theme.

## Translations

The language follows the gettext rules: `LANGUAGE` first (a colon-separated list such as `ja:en`), then `LC_ALL`, `LC_MESSAGES` and `LANG`. Without a `pt_BR` translation KawaraWM looks for `pt`, and with no match it uses English. `LANGUAGE` is ignored when the locale is `C`.

Translations are gettext PO files in [po/](po/), built into KawaraWM. In the source, English text is written as `tr("…")`, and text with values as `tr!("{count} windows", count = n)`.

To add a language:

1. Create `po/de.po` with `scripts/update-translations --init de` (`de` is the language code; use `pt_BR` for a regional variant).
2. Fill in each `msgstr` in `po/de.po`. Keep names such as `{count}` as they are; the word order may change. Lines starting with `#.` are notes for translators.
3. Add `("de", include_str!("../po/de.po"))` to `CATALOGS` in [src/locale.rs](src/locale.rs).
4. Run `cargo test` to check the translation for wrong names.

After changing or adding text, run `scripts/update-translations`. It updates the template [po/kawarawm.pot](po/kawarawm.pot) and every language's PO file, adding untranslated text with an empty translation. Tests fail when a Japanese translation is missing. Untranslated text shows in English. Plural forms are not supported. Text is drawn left to right without shaping, so right-to-left languages such as Arabic, and scripts that need glyph shaping, do not display correctly.

## Protocols

The bundled XML files are River's [window management protocol](https://codeberg.org/river/river/src/tag/v0.4.1/protocol/river-window-management-v1.xml) and [key binding protocol](https://codeberg.org/river/river/src/tag/v0.4.1/protocol/river-xkb-bindings-v1.xml) from v0.4.1, and the [layer-shell integration](https://codeberg.org/river/river/src/tag/v0.5.1/protocol/river-layer-shell-v1.xml), [input management](https://codeberg.org/river/river/src/tag/v0.5.1/protocol/river-input-management-v1.xml), [libinput configuration](https://codeberg.org/river/river/src/tag/v0.5.1/protocol/river-libinput-config-v1.xml) and [xkb configuration](https://codeberg.org/river/river/src/tag/v0.5.1/protocol/river-xkb-config-v1.xml) protocols from v0.5.1. Each keeps its MIT license notice from upstream. The v0.5 protocols are used only when River supports them; on River 0.4, KawaraWM runs without those features (keyboard and touchpad settings, layer-shell areas).

## License

[MIT License](LICENSE). The bundled River protocol XML files are under the MIT license stated in each file.
