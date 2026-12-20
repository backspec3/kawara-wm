"""GTK settings window. The running window manager owns and validates config changes."""
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import threading
import traceback
from pathlib import Path

import gi

gi.require_version("Gtk", "4.0")
from gi.repository import Gio, GLib, Gtk, Pango

# Translations of the window manager's language, sent with the initial settings.
TRANSLATIONS = {}


def tr(text):
    return TRANSLATIONS.get(text, text)


def send(op, **fields):
    print(json.dumps(dict(op=op, **fields)), flush=True)


def wpctl(*args):
    result = subprocess.run(["wpctl", *args], capture_output=True, text=True,
                            timeout=3, check=False, env={**os.environ, "LC_ALL": "C"})
    if result.returncode:
        raise RuntimeError(result.stderr.strip() or "WirePlumber is unavailable")
    return result.stdout


def sound_devices(text):
    devices = {"SINK": [], "SOURCE": []}
    section = None
    for line in text.splitlines():
        line = line.lstrip(" │├└─")
        if line.endswith(":"):
            section = {"Sinks:": "SINK", "Sources:": "SOURCE"}.get(line)
        elif section and (match := re.match(r"(\*?)\s*(\d+)\. (.+?)\s*(?:\[vol:.*)?$", line)):
            devices[section].append((match[2], match[3].strip(), bool(match[1])))
    return devices


# wlr-randr transform names and how the page shows them.
TRANSFORMS = ["normal", "90", "180", "270", "flipped", "flipped-90", "flipped-180", "flipped-270"]
DISPLAY_FIELDS = ("enabled", "mode", "scale", "x", "y", "transform")
KEEP_SECONDS = 15


def parse_wlr_randr(text):
    """Reads wlr-randr's plain output into the shape of its --json output."""
    heads, in_modes = [], False
    for line in text.splitlines():
        if not line.strip():
            continue
        if not line[0].isspace():
            match = re.match(r'(\S+)(?: "(.*)")?\s*$', line)
            heads.append({"name": match[1], "description": match[2] or "",
                          "modes": [], "enabled": True})
            in_modes = False
            continue
        if not heads:
            continue
        head, text = heads[-1], line.strip()
        mode = re.match(r"(\d+)x(\d+) px, ([\d.]+) Hz(?: \((.*)\))?$", text)
        if in_modes and mode:
            flags = (mode[4] or "").split(", ")
            head["modes"].append({"width": int(mode[1]), "height": int(mode[2]),
                                  "refresh": float(mode[3]), "preferred": "preferred" in flags,
                                  "current": "current" in flags})
            continue
        in_modes = False
        key, _, value = text.partition(":")
        value = value.strip()
        if key == "Modes":
            in_modes = True
        elif key == "Enabled":
            head["enabled"] = value == "yes"
        elif key == "Position" and "," in value:
            x, y = value.split(",", 1)
            head["position"] = {"x": int(x), "y": int(y)}
        elif key == "Transform":
            head["transform"] = value
        elif key == "Scale":
            head["scale"] = float(value)
    return heads


def wlr_randr_heads():
    """wlr-randr's view of the displays. Versions without --json print plain text."""
    def run(*args):
        return subprocess.run(["wlr-randr", *args], capture_output=True, text=True,
                              timeout=5, check=False)
    result = run("--json")
    if not result.returncode:
        return json.loads(result.stdout)
    plain = run()
    if plain.returncode:
        raise RuntimeError(plain.stderr.strip() or result.stderr.strip() or "wlr-randr failed")
    return parse_wlr_randr(plain.stdout)


def read_displays():
    """Connected displays as wlr-randr reports them, with the mode in config syntax."""
    displays = []
    for head in wlr_randr_heads():
        modes, current = {}, None
        for mode in head.get("modes", []):
            key = f"{mode['width']}x{mode['height']}@{mode['refresh']:.3f}"
            modes.setdefault(key, (mode["width"], mode["height"], mode["refresh"], mode.get("preferred", False)))
            if mode.get("current"):
                current = key
        preferred = next((key for key, mode in modes.items() if mode[3]), next(iter(modes), None))
        position = head.get("position") or {}
        description = head.get("description") or ""
        displays.append({
            "name": head["name"],
            "description": description.removesuffix(f" ({head['name']})").strip(),
            "modes": dict(sorted(modes.items(), key=lambda item: (-item[1][0] * item[1][1], -item[1][2]))),
            "enabled": bool(head.get("enabled")),
            "mode": current or preferred,
            "scale": round(float(head.get("scale") or 1.0), 3),
            "x": int(position.get("x", 0)),
            "y": int(position.get("y", 0)),
            "transform": head.get("transform") or "normal",
        })
    return displays


def logical_size(display):
    """Width and height in desktop coordinates, after rotation and scale."""
    width, height, _refresh, _preferred = display["modes"].get(display["mode"], (1920, 1080, 0, False))
    if display["transform"].endswith(("90", "270")):
        width, height = height, width
    scale = display["scale"] or 1
    return round(width / scale), round(height / scale)


def display_change(display):
    """The [[output]] entry the window manager saves for this display."""
    if not display["enabled"]:
        return {"name": display["name"], "enabled": False}
    change = {"name": display["name"], "enabled": True, "scale": display["scale"],
              "position": [display["x"], display["y"]], "transform": display["transform"]}
    if display["mode"]:
        change["mode"] = display["mode"]
    return change


class Settings:
    def __init__(self, app, initial):
        self.initial = initial
        self.wallpaper_dialog = None
        self.apk_dialog = None
        self.font_pattern = None
        self.audio_refreshing = False
        self.audio_updating = False
        self.audio_timers = {}
        self.audio_widgets = {}
        self.binding_edits = {}
        self.status = {}
        self.apply_buttons = {}
        self.displays = []
        self.display_live = []
        self.display_index = 0
        self.display_updating = False
        self.display_reading = False
        self.display_saving = False
        self.display_previous = None
        self.display_reverting = False
        self.display_countdown = None
        self.display_timer = None
        self.drag = None
        self.window = Gtk.ApplicationWindow(application=app, title=tr("KawaraWM Settings"))
        self.window.set_default_size(670, 550)
        self.window.connect("close-request", self.close)
        self.window.set_titlebar(Gtk.HeaderBar())
        self.notebook = Gtk.Notebook()
        self.notebook.set_scrollable(True)
        self.notebook.set_margin_top(12)
        self.notebook.set_margin_bottom(12)
        self.notebook.set_margin_start(12)
        self.notebook.set_margin_end(12)
        self.window.set_child(self.notebook)
        self.pages = {}
        pages = [
            ("wallpaper", tr("Wallpaper"), self.wallpaper),
            ("display", tr("Display"), self.display),
            ("font", tr("Font"), self.font),
            ("sound", tr("Sound"), self.sound),
            ("keyboard", tr("Keyboard"), self.keyboard),
            ("session", tr("Session"), self.session),
            ("shortcuts", tr("Shortcuts"), self.build_shortcuts),
        ]
        # The installed settings script may be newer than the running window manager.
        if "android_project" in initial:
            pages.insert(-1, ("android", tr("Android"), self.android))
        for name, title, build in pages:
            page = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=14)
            for margin in ("top", "bottom", "start", "end"):
                getattr(page, f"set_margin_{margin}")(16)
            tab = page
            if name != "shortcuts":
                tab = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER, vexpand=True)
                tab.set_child(page)
            self.pages[name] = self.notebook.append_page(tab, Gtk.Label(label=title))
            build(page)
        self.notebook.connect("switch-page", self.switch_page)
        self.show(initial["page"])
        GLib.timeout_add_seconds(2, self.refresh_sound)

    def show(self, page):
        if page in self.pages:
            if page == "android" and self.notebook.get_current_page() == self.pages[page]:
                send("android", action="refresh")
            self.notebook.set_current_page(self.pages[page])
        if page == "display" and not self.display_dirty():
            self.refresh_displays()
        if page == "shortcuts":
            self.search.set_text("")
            self.shortcut_scroll.get_vadjustment().set_value(0)
            self.search.grab_focus()
        self.window.present()

    def switch_page(self, _tabs, _page, index):
        if index != self.pages["wallpaper"]:
            send("cancel_preview")
        if index == self.pages["sound"]:
            GLib.idle_add(self.refresh_sound_once)
        if index == self.pages["display"] and not self.display_dirty():
            self.refresh_displays()
        if index == self.pages.get("android"):
            send("android", action="refresh")

    def close(self, _window):
        if self.display_countdown is not None:
            # Closing the window does not count as confirming the new display settings.
            self.revert_displays()
        if self.wallpaper_dialog is not None:
            self.wallpaper_dialog.destroy()
            self.wallpaper_dialog = None
        if self.apk_dialog is not None:
            self.apk_dialog.destroy()
            self.apk_dialog = None
        send("cancel_preview")
        return False

    def labeled(self, box, name, widget):
        row = Gtk.Box(spacing=14)
        label = Gtk.Label(label=name, xalign=0)
        label.set_hexpand(True)
        row.append(label)
        row.append(widget)
        box.append(row)

    def button(self, name, callback):
        button = Gtk.Button(label=name)
        button.connect("clicked", lambda _button: callback())
        return button

    def footer(self, box, page, apply=None):
        row = Gtk.Box(spacing=10)
        status = Gtk.Label(xalign=0, wrap=True)
        status.set_hexpand(True)
        self.status[page] = status
        row.append(status)
        if apply:
            button = self.button(tr("Apply"), apply)
            button.add_css_class("suggested-action")
            self.apply_buttons[page] = button
            row.append(button)
        box.append(row)

    def apply(self, page, changes):
        if not changes:
            self.status[page].set_label(tr("No changes"))
            return
        if page in self.apply_buttons:
            self.apply_buttons[page].set_sensitive(False)
        send("apply", page=page, changes=changes)

    def response(self, response):
        if "android" in response and "android" in self.pages:
            self.android_response(response["android"])
        if "bindings" in response:
            self.update_bindings(response["bindings"])
        if "show" in response:
            self.show(response["show"])
            return False
        if "page" not in response:
            return False
        page = response["page"]
        if (response.get("saved") or response.get("apply")) and page in self.apply_buttons:
            self.apply_buttons[page].set_sensitive(True)
            if page == "shortcuts":
                self.shortcuts.set_sensitive(True)
        if response.get("error"):
            self.status[page].set_label(response["error"])
            if page == "session":
                self.restore_on_login.set_active(self.initial["restore_on_login"])
        elif response.get("saved"):
            if page == "shortcuts":
                self.binding_edits.clear()
                self.initial["bindings"] = response["settings"]["bindings"]
                self.refresh_bindings()
            else:
                self.update_bindings(response["settings"]["bindings"])
            self.initial.update(response["settings"])
            self.status[page].set_label(tr("Saved and applied"))
            if page == "font":
                self.font_pattern = None
                self.font_current.set_label(self.initial.get("font") or tr("System default"))
        else:
            self.status[page].set_label("")
        if page == "display":
            self.display_response(response)
        return False

    def android(self, page):
        self.android_status = Gtk.Label(label=tr("Checking Waydroid…"), xalign=0, wrap=True)
        page.append(self.android_status)
        self.android_guide = Gtk.LinkButton(label=tr("Waydroid setup instructions"))
        self.android_guide.set_halign(Gtk.Align.START)
        self.android_guide.set_visible(False)
        page.append(self.android_guide)
        self.android_google_play = Gtk.CheckButton(label=tr("Include Google Play Store"), active=True)
        self.android_google_play.set_visible(False)
        page.append(self.android_google_play)
        self.android_match_language = Gtk.CheckButton(label=tr("Use the Linux display language"), active=True)
        self.android_match_language.set_visible(False)
        page.append(self.android_match_language)
        self.android_certification = Gtk.LinkButton(
            label=tr("Google Play certification instructions"),
            uri="https://docs.waydro.id/faq/google-play-certification")
        self.android_certification.set_halign(Gtk.Align.START)
        self.android_certification.set_visible(False)
        page.append(self.android_certification)
        self.android_network = Gtk.Label(xalign=0, wrap=True)
        self.android_network.set_visible(False)
        page.append(self.android_network)
        self.android_network_guide = Gtk.LinkButton(
            label=tr("Waydroid networking help"),
            uri="https://docs.waydro.id/debugging/networking-issues")
        self.android_network_guide.set_halign(Gtk.Align.START)
        self.android_network_guide.set_visible(False)
        page.append(self.android_network_guide)
        self.android_language_warning = Gtk.Label(xalign=0, wrap=True)
        self.android_language_warning.set_visible(False)
        page.append(self.android_language_warning)
        self.android_adds_repo = False
        self.android_firewall = None
        self.android_buttons = {}
        for action, label, callback in [
            ("add", tr("Add Android mode"), self.add_android),
            ("open", tr("Open Android mode"), lambda: send("android", action="open")),
            ("open_windowed", tr("Open in a window"), lambda: send("android", action="open_windowed")),
            ("open_language", tr("Open Android language settings"), lambda: send("android", action="open_language")),
            ("check_network", tr("Check Android connectivity"), lambda: send("android", action="check_network")),
            ("repair_network", tr("Set up Waydroid firewall rules…"), self.repair_android_network),
            ("install_apk", tr("Install APK…"), self.choose_apk),
            ("stop", tr("Stop Android"), lambda: send("android", action="stop")),
            ("change_image", tr("Switch to an image with Google Play…"), self.change_android_image),
            ("disable", tr("Disable KawaraWM integration"), lambda: send("android", action="disable")),
            ("refresh", tr("Check again"), lambda: send("android", action="refresh")),
        ]:
            button = self.button(label, callback)
            button.set_halign(Gtk.Align.START)
            button.set_visible(False)
            self.android_buttons[action] = button
            page.append(button)
        self.android_project_saved = self.initial["android_project"]
        self.android_project = Gtk.SpinButton.new_with_range(1, 9, 1)
        self.android_project.set_value(self.android_project_saved)
        self.labeled(page, tr("Android project"), self.android_project)
        self.footer(page, "android", lambda: self.apply("android", {
            "project": self.android_project.get_value_as_int(),
        }))

    def android_response(self, state):
        status = state.get("status") or {}
        setup = status.get("setup")
        enabled = state["enabled"]
        ready = setup == "ready"
        busy = bool(state["progress"])
        elsewhere = status.get("elsewhere", False)
        here = status.get("here", False)
        automatic = status.get("automatic", False)
        self.android_adds_repo = status.get("adds_repository", False)
        self.android_firewall = status.get("firewall")
        image = status.get("image")
        if elsewhere:
            summary = tr("Waydroid is running on another desktop.")
        elif here:
            summary = tr("Android is running on this desktop.")
        elif image == "google_play":
            summary = tr("Waydroid is ready with Google Play Store.")
        elif image == "vanilla":
            summary = tr("The installed Android image has no Google Play Store.")
        elif ready:
            summary = tr("Waydroid is ready.")
        elif setup == "uninitialized":
            summary = tr("Waydroid needs an Android image.")
        elif setup == "missing":
            summary = tr("Waydroid is not installed.")
        else:
            summary = ""
        self.android_status.set_label(state["progress"] or state["error"] or summary)
        self.android_guide.set_visible(not ready and not busy)
        self.android_guide.set_uri(
            "https://docs.bazzite.gg/Installing_and_Managing_Software/Waydroid_Setup_Guide/"
            if status.get("bazzite") else "https://docs.waydro.id/usage/install-on-desktops")
        self.android_google_play.set_visible(
            bool(self.initial.get("android_image_selection") and automatic and not ready))
        self.android_google_play.set_sensitive(not busy)
        self.android_match_language.set_visible(
            bool(self.initial.get("android_language_selection") and automatic and not ready))
        self.android_match_language.set_sensitive(not busy)
        self.android_certification.set_visible(image == "google_play")
        network = status.get("network")
        if network == "online":
            network_note = tr("Android can reach the internet over IPv4, DNS and HTTPS.")
        elif network == "host_unreachable":
            network_note = tr("Linux could not reach the connectivity test. Check the host connection first.")
        elif network == "android_not_running":
            network_note = tr("Start Android before checking its connection.")
        elif network == "no_address":
            network_note = tr("Android has no IPv4 address.")
        elif network == "dns":
            network_note = tr("Android has an IPv4 address but could not resolve the test domain.")
        elif network == "https":
            network_note = tr("Android has an IPv4 address but could not reach the HTTPS test.")
        elif network == "unknown":
            network_note = tr("The Android connection could not be verified. You can run the check again.")
        else:
            network_note = ""
        self.android_network.set_label(network_note)
        self.android_network.set_visible(enabled and bool(network_note))
        self.android_network_guide.set_visible(
            enabled and network not in (None, "online", "android_not_running"))
        language_error = status.get("language_error")
        self.android_language_warning.set_visible(enabled and bool(language_error))
        if language_error:
            self.android_language_warning.set_label(
                tr("Linux display language could not be applied. Open Android language settings to choose it.") +
                "\n" + language_error)
        if ready:
            add_label = tr("Use existing Waydroid")
        elif setup == "missing":
            add_label = tr("Install Waydroid and add Android mode")
        else:
            add_label = tr("Add Android mode")
        self.android_buttons["add"].set_label(add_label)
        self.android_buttons["open"].set_label(
            tr("Return to Linux") if state["active"] else tr("Open Android mode"))
        for action, visible in {
            "add": (ready and not enabled) or (bool(automatic) and not ready),
            "open": enabled,
            "open_windowed": enabled and state.get("windowed_supported", False),
            "open_language": enabled and ready,
            "check_network": enabled and ready and status.get("can_check_network", False),
            "repair_network": enabled and bool(self.android_firewall),
            "install_apk": enabled,
            "stop": enabled,
            "change_image": bool(status.get("can_change_image")),
            "disable": enabled,
            "refresh": True,
        }.items():
            button = self.android_buttons[action]
            button.set_visible(visible)
            allowed = {
                "open": state["active"] or (not elsewhere and (ready or setup is None)),
                "open_windowed": not elsewhere and (ready or setup is None),
                "open_language": not elsewhere,
                "check_network": here,
                "repair_network": here,
                "install_apk": here,
                "stop": here,
                "change_image": not (here or elsewhere),
            }.get(action, True)
            button.set_sensitive(not busy and allowed)
        if state["project"] != self.android_project_saved:
            self.android_project_saved = state["project"]
            self.android_project.set_value(state["project"])

    def add_android(self):
        image = ("google_play" if self.android_google_play.get_visible()
                 and self.android_google_play.get_active() else "vanilla")
        match_language = (self.android_match_language.get_visible()
                          and self.android_match_language.get_active())
        adds_repository = self.android_adds_repo

        def install():
            send("android", action="add", image=image,
                 match_language=match_language, allow_repository=adds_repository)

        if adds_repository:
            self.confirm_android(
                tr("Install Waydroid on Ubuntu?"),
                tr("If Ubuntu's configured repositories have no Waydroid package, KawaraWM will add the signed repository at repo.waydro.id. APT will also use it for future Waydroid updates."),
                tr("Install Waydroid"), install)
        else:
            install()

    def repair_android_network(self):
        firewall = self.android_firewall
        if firewall == "ufw":
            details = tr("Allow Waydroid DHCP and DNS on waydroid0 and IPv4 forwarding through the current uplink. The rules are saved in UFW.")
        else:
            details = tr("Add a firewalld zone for waydroid0 with DHCP, DNS and outgoing IPv4 forwarding. Applying it reloads firewalld and clears runtime-only changes.")
        self.confirm_android(
            tr("Apply Waydroid firewall rules?"), details, tr("Apply rules"),
            lambda: send("android", action="repair_network", firewall=firewall))

    def change_android_image(self):
        self.confirm_android(
            tr("Switch to an image with Google Play?"),
            tr("This replaces the Android system image. Back up any important Android data before continuing. In Waydroid's setup window, choose Android with Google Apps."),
            tr("Open Waydroid setup"), lambda: send("android", action="change_image"))

    def confirm_android(self, title, details, accept, callback):
        dialog = Gtk.MessageDialog(
            transient_for=self.window, modal=True, text=title, secondary_text=details)
        dialog.add_button(tr("Cancel"), Gtk.ResponseType.CANCEL)
        dialog.add_button(accept, Gtk.ResponseType.ACCEPT)
        dialog.set_default_response(Gtk.ResponseType.CANCEL)

        def response(dialog, response_id):
            dialog.destroy()
            if response_id == Gtk.ResponseType.ACCEPT:
                callback()

        dialog.connect("response", response)
        dialog.present()

    def choose_apk(self):
        if self.apk_dialog is not None:
            return
        dialog = Gtk.FileChooserNative.new(tr("Choose an APK"), self.window,
                                           Gtk.FileChooserAction.OPEN, None, None)
        packages = Gtk.FileFilter(name=tr("Android packages"))
        packages.add_suffix("apk")
        dialog.add_filter(packages)

        def selected(chooser, response):
            file = chooser.get_file() if response == Gtk.ResponseType.ACCEPT else None
            self.apk_dialog = None
            chooser.destroy()
            if file and (path := file.get_path()):
                send("android", action="install_apk", path=path)

        dialog.connect("response", selected)
        self.apk_dialog = dialog
        dialog.show()

    def wallpaper(self, page):
        self.theme = Gtk.ComboBoxText()
        for key, title in [("dark", tr("Dark")), ("light", tr("Light"))]:
            self.theme.append(key, title)
        self.theme.set_active_id(self.initial["theme"])
        # The colors apply as soon as they are chosen, without the Apply button further down.
        self.theme.connect("changed", lambda combo: combo.get_active_id() != self.initial["theme"]
                           and self.apply("wallpaper", {"theme": combo.get_active_id()}))
        self.labeled(page, tr("Panel and menu colors"), self.theme)
        self.wallpaper_path = self.initial.get("wallpaper") or ""
        self.wallpaper_label = Gtk.Label(label=self.wallpaper_path or tr("Built-in wallpaper"),
                                         xalign=0, wrap=True, selectable=True)
        page.append(self.wallpaper_label)
        self.picture = Gtk.Picture(can_shrink=True, vexpand=True)
        self.picture.set_size_request(1, 190)
        if self.wallpaper_path:
            self.picture.set_filename(self.wallpaper_path)
        page.append(self.picture)
        buttons = Gtk.Box(spacing=10)
        buttons.append(self.button(tr("Choose image…"), self.choose_wallpaper))
        buttons.append(self.button(tr("Use built-in wallpaper"), lambda: self.set_wallpaper("")))
        page.append(buttons)
        self.wallpaper_mode = Gtk.ComboBoxText()
        for key, title in [("fill", tr("Fill")), ("fit", tr("Fit")),
                           ("stretch", tr("Stretch")), ("center", tr("Center"))]:
            self.wallpaper_mode.append(key, title)
        self.wallpaper_mode.set_active_id(self.initial["wallpaper_mode"])
        self.labeled(page, tr("Image placement"), self.wallpaper_mode)
        preview = Gtk.Box(spacing=8)
        preview.append(self.button(tr("Preview on desktop"),
                                   lambda: send("preview", path=self.wallpaper_path, mode=self.wallpaper_mode.get_active_id())))
        preview.append(self.button(tr("Cancel preview"), lambda: send("cancel_preview")))
        page.append(preview)
        self.footer(page, "wallpaper", self.apply_wallpaper)

    def choose_wallpaper(self):
        if self.wallpaper_dialog is not None:
            return
        dialog = Gtk.FileChooserNative.new(tr("Choose wallpaper"), self.window,
                                           Gtk.FileChooserAction.OPEN, None, None)
        images = Gtk.FileFilter(name=tr("PNG and JPEG images"))
        images.add_mime_type("image/png")
        images.add_mime_type("image/jpeg")
        dialog.add_filter(images)

        def selected(chooser, response):
            file = chooser.get_file() if response == Gtk.ResponseType.ACCEPT else None
            self.wallpaper_dialog = None
            chooser.destroy()
            if file and (path := file.get_path()):
                self.set_wallpaper(path)

        dialog.connect("response", selected)
        self.wallpaper_dialog = dialog
        dialog.show()

    def set_wallpaper(self, path):
        self.wallpaper_path = path
        self.wallpaper_label.set_label(path or tr("Built-in wallpaper"))
        self.picture.set_filename(path or None)

    def apply_wallpaper(self):
        self.apply("wallpaper", {key: value for key, value in {
            "wallpaper": self.wallpaper_path, "wallpaper_mode": self.wallpaper_mode.get_active_id(),
        }.items() if value != (self.initial[key] or "")})

    def display(self, page):
        self.display_area = Gtk.DrawingArea(content_height=190, hexpand=True)
        self.display_area.set_draw_func(self.draw_displays)
        drag = Gtk.GestureDrag()
        drag.connect("drag-begin", self.drag_begin)
        drag.connect("drag-update", self.drag_update)
        drag.connect("drag-end", lambda *_args: setattr(self, "drag", None))
        self.display_area.add_controller(drag)
        frame = Gtk.Frame(child=self.display_area)
        page.append(frame)
        page.append(Gtk.Label(label=tr("Drag a display to arrange it."), xalign=0,
                              css_classes=["dim-label"]))
        self.display_targets = {}
        for key, title in (("primary_output", tr("Primary display")),
                           ("game_output", tr("Game display"))):
            if key in self.initial:
                combo = Gtk.ComboBoxText()
                self.display_targets[key] = combo
                self.labeled(page, title, combo)
        self.refresh_display_targets(self.initial)
        self.display_select = Gtk.ComboBoxText()
        self.display_select.connect("changed", self.select_display)
        self.labeled(page, tr("Display"), self.display_select)
        self.display_enabled = Gtk.Switch(valign=Gtk.Align.CENTER)
        self.display_enabled.connect("notify::active", self.edit_display, "enabled")
        self.labeled(page, tr("Use this display"), self.display_enabled)
        self.display_mode = Gtk.ComboBoxText()
        self.display_mode.connect("changed", self.edit_display, "mode")
        self.labeled(page, tr("Resolution and refresh rate"), self.display_mode)
        self.display_scale = Gtk.SpinButton.new_with_range(0.5, 4, 0.25)
        self.display_scale.set_digits(2)
        self.display_scale.connect("value-changed", self.edit_display, "scale")
        self.labeled(page, tr("Scale"), self.display_scale)
        self.display_transform = Gtk.ComboBoxText()
        for key, title in zip(TRANSFORMS, [
                tr("Normal"), "90°", "180°", "270°", tr("Flipped"),
                tr("Flipped") + " 90°", tr("Flipped") + " 180°", tr("Flipped") + " 270°"]):
            self.display_transform.append(key, title)
        self.display_transform.connect("changed", self.edit_display, "transform")
        self.labeled(page, tr("Rotation"), self.display_transform)
        position = Gtk.Box(spacing=6)
        self.display_x = Gtk.SpinButton.new_with_range(-32768, 32767, 1)
        self.display_y = Gtk.SpinButton.new_with_range(-32768, 32767, 1)
        for axis, spin in (("x", self.display_x), ("y", self.display_y)):
            spin.connect("value-changed", self.edit_display, axis)
            position.append(Gtk.Label(label=axis.upper()))
            position.append(spin)
        self.labeled(page, tr("Position"), position)
        self.display_controls = [self.display_select, self.display_enabled, self.display_mode,
                                 self.display_scale, self.display_transform, position]
        buttons = Gtk.Box(spacing=10)
        buttons.append(self.button(tr("Reload"), self.refresh_displays))
        buttons.append(self.button(tr("Advanced display settings…"), self.advanced_displays))
        page.append(buttons)
        self.display_keep = Gtk.Box(spacing=10, visible=False)
        self.display_keep_label = Gtk.Label(xalign=0, wrap=True, hexpand=True)
        self.display_keep.append(self.display_keep_label)
        self.display_keep.append(self.button(tr("Revert"), self.revert_displays))
        keep = self.button(tr("Keep"), self.keep_displays)
        keep.add_css_class("suggested-action")
        self.display_keep.append(keep)
        page.append(self.display_keep)
        self.footer(page, "display", self.apply_displays)
        self.show_display_controls()

    def display_dirty(self):
        return self.displays != self.display_live or bool(self.display_target_changes())

    def display_target_changes(self):
        return {key: combo.get_active_id() or None
                for key, combo in self.display_targets.items()
                if (combo.get_active_id() or None) != self.initial.get(key)}

    def refresh_display_targets(self, values=None):
        enabled = [display for display in self.displays if display["enabled"]]
        names = {display["name"] for display in enabled}
        for key, combo in self.display_targets.items():
            selected = (combo.get_active_id() if values is None else values.get(key)) or ""
            combo.remove_all()
            combo.append("", tr("Automatic"))
            for display in enabled:
                name, description = display["name"], display["description"]
                combo.append(name, f"{name} — {description}" if description else name)
            if selected and selected not in names:
                combo.append(selected, tr("{display} (unavailable)").format(display=selected))
            combo.set_active_id(selected)

    def refresh_displays(self):
        if self.display_reading:
            return
        self.display_reading = True
        def read():
            try:
                displays, error = read_displays(), ""
            except FileNotFoundError:
                displays, error = [], tr("Display configuration needs wlr-randr")
            except (OSError, ValueError, KeyError, TypeError, RuntimeError,
                    subprocess.SubprocessError) as failure:
                displays, error = [], str(failure)
            GLib.idle_add(self.update_displays, displays, error)
        threading.Thread(target=read, daemon=True).start()

    def update_displays(self, displays, error):
        self.display_reading = False
        name = self.displays[self.display_index]["name"] if self.displays else None
        self.display_live = displays
        self.displays = [dict(display) for display in displays]
        names = [display["name"] for display in displays]
        self.display_index = names.index(name) if name in names else 0
        self.display_updating = True
        self.display_select.remove_all()
        for display in displays:
            label = display["name"] + (f" — {display['description']}" if display["description"] else "")
            self.display_select.append(display["name"], label)
        self.display_updating = False
        self.refresh_display_targets()
        self.show_display_controls()
        if error:
            self.status["display"].set_label(error)
        return False

    def show_display_controls(self):
        display = self.displays[self.display_index] if self.displays else None
        for widget in self.display_controls:
            widget.set_sensitive(display is not None)
        self.apply_buttons["display"].set_sensitive(
            not self.display_saving and (display is not None or bool(self.display_targets)))
        self.display_area.queue_draw()
        if display is None:
            return
        self.display_updating = True
        self.display_select.set_active_id(display["name"])
        self.display_enabled.set_active(display["enabled"])
        self.display_mode.remove_all()
        for key, (width, height, refresh, preferred) in display["modes"].items():
            label = f"{width} × {height}   {refresh:.2f} Hz"
            self.display_mode.append(key, label + ("   " + tr("(recommended)") if preferred else ""))
        self.display_mode.set_active_id(display["mode"])
        self.display_scale.set_value(display["scale"])
        self.display_transform.set_active_id(display["transform"])
        self.display_x.set_value(display["x"])
        self.display_y.set_value(display["y"])
        for widget in self.display_controls[2:]:
            widget.set_sensitive(display["enabled"])
        self.display_updating = False

    def select_display(self, box):
        if self.display_updating or box.get_active() < 0:
            return
        self.display_index = box.get_active()
        self.show_display_controls()

    def edit_display(self, widget, *args):
        if self.display_updating or not self.displays:
            return
        field = args[-1]
        display = self.displays[self.display_index]
        if field == "enabled":
            display["enabled"] = widget.get_active()
        elif field in ("mode", "transform"):
            if widget.get_active_id() is None:
                return
            display[field] = widget.get_active_id()
        elif field == "scale":
            display["scale"] = round(widget.get_value(), 3)
        else:
            display[field] = widget.get_value_as_int()
        self.status["display"].set_label("")
        if field == "enabled":
            self.refresh_display_targets()
            self.show_display_controls()
        self.display_area.queue_draw()

    def preview_geometry(self, width, height):
        """Scale and offset that fit every enabled display into the preview area."""
        shown = [display for display in self.displays if display["enabled"]]
        if not shown:
            return None
        boxes = [(d["x"], d["y"], *logical_size(d)) for d in shown]
        left = min(x for x, _y, _w, _h in boxes)
        top = min(y for _x, y, _w, _h in boxes)
        right = max(x + w for x, _y, w, _h in boxes)
        bottom = max(y + h for _x, y, _w, h in boxes)
        margin = 16
        factor = min((width - 2 * margin) / max(right - left, 1),
                     (height - 2 * margin) / max(bottom - top, 1))
        offset_x = (width - (right - left) * factor) / 2 - left * factor
        offset_y = (height - (bottom - top) * factor) / 2 - top * factor
        return factor, offset_x, offset_y

    def draw_displays(self, _area, cr, width, height):
        geometry = self.preview_geometry(width, height)
        if geometry is None:
            return
        factor, offset_x, offset_y = geometry
        cr.select_font_face("Sans")
        cr.set_font_size(13)
        for index, display in enumerate(self.displays):
            if not display["enabled"]:
                continue
            w, h = logical_size(display)
            x, y = offset_x + display["x"] * factor, offset_y + display["y"] * factor
            selected = index == self.display_index
            cr.rectangle(x + 1, y + 1, w * factor - 2, h * factor - 2)
            cr.set_source_rgba(*((0.21, 0.52, 0.89, 0.85) if selected else (0.5, 0.5, 0.55, 0.6)))
            cr.fill_preserve()
            cr.set_source_rgb(0.1, 0.1, 0.12)
            cr.set_line_width(1)
            cr.stroke()
            extents = cr.text_extents(display["name"])
            cr.move_to(x + (w * factor - extents.width) / 2, y + (h * factor + extents.height) / 2)
            cr.set_source_rgb(1, 1, 1)
            cr.show_text(display["name"])

    def drag_begin(self, gesture, start_x, start_y):
        area = self.display_area
        geometry = self.preview_geometry(area.get_width(), area.get_height())
        if geometry is None:
            return
        factor, offset_x, offset_y = geometry
        for index, display in enumerate(self.displays):
            w, h = logical_size(display)
            x, y = offset_x + display["x"] * factor, offset_y + display["y"] * factor
            if display["enabled"] and x <= start_x <= x + w * factor and y <= start_y <= y + h * factor:
                self.display_index = index
                # The preview scale is fixed during a drag so the display follows the pointer.
                self.drag = (index, display["x"], display["y"], factor)
                self.show_display_controls()
                return
        gesture.set_state(Gtk.EventSequenceState.DENIED)

    def drag_update(self, _gesture, dx, dy):
        if self.drag is None:
            return
        index, start_x, start_y, factor = self.drag
        display = self.displays[index]
        w, h = logical_size(display)
        x, y = start_x + dx / factor, start_y + dy / factor
        reach = 12 / factor
        def snap(value, size, edges):
            best = None
            for edge in edges:
                for candidate in (edge, edge - size):
                    if abs(candidate - value) <= reach and (best is None or abs(candidate - value) < abs(best - value)):
                        best = candidate
            return value if best is None else best
        others = [(d["x"], d["y"], *logical_size(d)) for i, d in enumerate(self.displays)
                  if i != index and d["enabled"]]
        x = snap(x, w, [edge for ox, _oy, ow, _oh in others for edge in (ox, ox + ow)])
        y = snap(y, h, [edge for _ox, oy, _ow, oh in others for edge in (oy, oy + oh)])
        display["x"], display["y"] = round(x), round(y)
        self.show_display_controls()

    def advanced_displays(self):
        command = self.initial.get("display_settings") or "wdisplays"
        program = (shlex.split(command) or [""])[0]
        if not shutil.which(program):
            self.status["display"].set_label(
                tr("{program} was not found; install it or change display_settings in [commands]")
                .format(program=program))
            return
        subprocess.Popen(["sh", "-c", command], stdin=subprocess.DEVNULL,
                         stdout=subprocess.DEVNULL, start_new_session=True)

    def send_displays(self, changes):
        self.display_saving = True
        for combo in self.display_targets.values():
            combo.set_sensitive(False)
        self.show_display_controls()
        send("apply", page="display", changes=changes)

    def apply_displays(self):
        if self.display_saving:
            return
        if self.display_countdown is not None:
            self.keep_displays()
        changes = self.display_target_changes()
        if self.displays != self.display_live:
            shown = [display for display in self.displays if display["enabled"]]
            if not shown:
                self.status["display"].set_label(tr("At least one display must stay on"))
                return
            left = min(display["x"] for display in shown)
            top = min(display["y"] for display in shown)
            for display in self.displays:
                # Keep the desktop's top-left corner at 0,0.
                display["x"] -= left
                display["y"] -= top
        live = {display["name"]: display for display in self.display_live}
        changed = [display for display in self.displays
                   if any(display[key] != live.get(display["name"], {}).get(key) for key in DISPLAY_FIELDS)]
        if changed:
            self.display_previous = {key: self.initial.get(key) for key in changes}
            self.display_previous["outputs"] = [
                display_change(live[display["name"]]) for display in changed if display["name"] in live]
            changes["outputs"] = [display_change(display) for display in changed]
        if not changes:
            self.show_display_controls()
            self.status["display"].set_label(tr("No changes"))
            return
        self.send_displays(changes)

    def display_response(self, response):
        self.display_saving = False
        for combo in self.display_targets.values():
            combo.set_sensitive(True)
        self.show_display_controls()
        reverting, self.display_reverting = self.display_reverting, False
        if not response.get("saved"):
            # Keep the edits so they can be corrected; the window manager restored the file.
            self.display_previous = None
            return
        if reverting:
            self.refresh_display_targets(self.initial)
            self.status["display"].set_label(tr("Reverted to the previous display settings"))
        elif self.display_previous:
            self.display_countdown = KEEP_SECONDS
            self.display_keep.set_visible(True)
            self.status["display"].set_label(tr("Keep these display settings?"))
            self.tick_display_countdown()
            self.display_timer = GLib.timeout_add_seconds(1, self.tick_display_countdown)
        if reverting or self.display_previous:
            # wlr-randr has applied the change; show what the displays now use.
            GLib.timeout_add(600, lambda: self.refresh_displays() and False)

    def tick_display_countdown(self):
        if self.display_countdown <= 0:
            self.display_timer = None
            self.revert_displays()
            return False
        self.display_keep_label.set_label(
            tr("Reverting in {seconds} s unless you keep the new settings.")
            .format(seconds=self.display_countdown))
        self.display_countdown -= 1
        return True

    def keep_displays(self):
        if self.display_timer is not None:
            GLib.source_remove(self.display_timer)
            self.display_timer = None
        self.display_countdown = None
        self.display_previous = None
        self.display_keep.set_visible(False)
        self.status["display"].set_label(tr("Saved and applied"))

    def revert_displays(self):
        previous = self.display_previous
        self.keep_displays()
        if previous:
            self.display_reverting = True
            self.send_displays(previous)
            self.status["display"].set_label(tr("Reverted to the previous display settings"))

    def font(self, page):
        self.font_current = Gtk.Label(label=self.initial.get("font") or tr("System default"),
                                      wrap=True, xalign=0)
        page.append(self.font_current)
        chooser = Gtk.FontButton(use_font=True)
        chooser.set_level(Gtk.FontChooserLevel.STYLE)
        self.labeled(page, tr("Panel and launcher"), chooser)
        self.font_sample = Gtk.Label(label="KawaraWM 123\n瓦のあるデスクトップ", vexpand=True, wrap=True)
        page.append(self.font_sample)
        def selected(button):
            face = button.get_font_face()
            family = button.get_font_family()
            if family:
                self.font_pattern = family.get_name() + (f":style={face.get_face_name()}" if face else "")
                attrs = Pango.AttrList()
                attrs.insert(Pango.attr_font_desc_new(button.get_font_desc()))
                self.font_sample.set_attributes(attrs)
        chooser.connect("font-set", selected)
        def reset():
            self.font_pattern = ""
            self.font_sample.set_attributes(None)
        default = self.button(tr("Use system default"), reset)
        page.append(default)
        self.footer(page, "font", lambda: self.apply("font", {} if self.font_pattern is None else {"font": self.font_pattern}))
        if self.initial["font_override"]:
            for widget in (chooser, default, self.apply_buttons["font"]):
                widget.set_sensitive(False)
            self.status["font"].set_label(tr("KAWARAWM_FONT is set"))

    def session(self, page):
        # Saved as soon as it is switched, like the colors on the wallpaper page.
        self.restore_on_login = Gtk.Switch(valign=Gtk.Align.CENTER,
                                           active=self.initial["restore_on_login"])
        self.restore_on_login.connect(
            "notify::active", lambda switch, _param: switch.get_active() != self.initial["restore_on_login"]
            and self.apply("session", {"restore_on_login": switch.get_active()}))
        self.labeled(page, tr("Open the previous windows at login"), self.restore_on_login)
        note = tr("Window placement is saved automatically 30 seconds after windows change, and when you log out, restart or shut down from the power menu.")
        page.append(Gtk.Label(label=note, xalign=0, wrap=True))
        self.footer(page, "session")

    def sound(self, page):
        for target, title in [("SINK", tr("Output")), ("SOURCE", tr("Input"))]:
            device = Gtk.ComboBoxText(hexpand=True)
            self.labeled(page, title, device)
            volume = Gtk.Scale.new_with_range(Gtk.Orientation.HORIZONTAL, 0, 100, 1)
            volume.set_hexpand(True)
            volume.set_draw_value(True)
            mute = Gtk.CheckButton(label=tr("Mute"))
            line = Gtk.Box(spacing=14)
            line.append(volume)
            line.append(mute)
            page.append(line)
            self.audio_widgets[target] = (device, volume, mute)
            device.connect("changed", self.select_device)
            volume.connect("value-changed", self.set_volume, target)
            mute.connect("toggled", self.mute, target)
        page.append(self.button(tr("Open detailed sound settings…"),
                                lambda: self.audio_command(["pavucontrol"], external=True)))
        self.footer(page, "sound")

    def refresh_sound_once(self):
        self.refresh_sound()
        return False

    def refresh_sound(self):
        if self.notebook.get_current_page() != self.pages["sound"] or self.audio_refreshing:
            return True
        self.audio_refreshing = True
        def read():
            try:
                devices = sound_devices(wpctl("status"))
                values = {}
                for target in devices:
                    for _id, _label, default in devices[target]:
                        if default:
                            raw = wpctl("get-volume", f"@DEFAULT_AUDIO_{target}@")
                            values[target] = (round(float(raw.split()[1]) * 100), "[MUTED]" in raw)
                            break
                GLib.idle_add(self.update_audio, devices, values, "")
            except (OSError, ValueError, IndexError, RuntimeError, subprocess.SubprocessError) as error:
                GLib.idle_add(self.update_audio, {}, {}, str(error))
        threading.Thread(target=read, daemon=True).start()
        return True

    def update_audio(self, devices, values, error):
        self.audio_refreshing = False
        self.audio_updating = True
        for target, (box, slider, mute) in self.audio_widgets.items():
            box.remove_all()
            for device, name, default in devices.get(target, []):
                box.append(device, name)
                if default:
                    box.set_active_id(device)
            if target in values and target not in self.audio_timers:
                volume, muted = values[target]
                slider.set_value(volume)
                mute.set_active(muted)
            for widget in (slider, mute):
                widget.set_sensitive(target in values)
        self.audio_updating = False
        if error:
            self.status["sound"].set_label(error)
        return False

    def audio_command(self, args, external=False):
        def run():
            try:
                if external:
                    subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
                else:
                    wpctl(*args)
            except (OSError, RuntimeError, subprocess.SubprocessError) as error:
                message = str(error)
            else:
                message = ""
            GLib.idle_add(self.audio_finished, message)
        threading.Thread(target=run, daemon=True).start()

    def audio_finished(self, error):
        self.status["sound"].set_label(error)
        self.refresh_sound()
        return False

    def select_device(self, box):
        if not self.audio_updating and box.get_active_id():
            self.audio_command(["set-default", box.get_active_id()])

    def mute(self, button, target):
        if not self.audio_updating:
            self.audio_command(["set-mute", f"@DEFAULT_AUDIO_{target}@", str(int(button.get_active()))])

    def set_volume(self, slider, target):
        if self.audio_updating:
            return
        if target in self.audio_timers:
            GLib.source_remove(self.audio_timers.pop(target))
        def commit():
            self.audio_timers.pop(target, None)
            self.audio_command(["set-volume", f"@DEFAULT_AUDIO_{target}@", f"{round(slider.get_value())}%"])
            return False
        self.audio_timers[target] = GLib.timeout_add(150, commit)

    def keyboard(self, page):
        self.keyboard_widgets = {}
        for key, title in [("layout", tr("Layouts (e.g. jp,us)")),
                           ("variant", tr("Variant")), ("options", tr("Options"))]:
            if key == "layout":
                selector = Gtk.ComboBoxText.new_with_entry()
                try:
                    layouts = Path("/usr/share/X11/xkb/rules/base.lst").read_text().split("! layout", 1)[1].split("!", 1)[0]
                    for line in layouts.splitlines():
                        if fields := line.split(None, 1):
                            selector.append(fields[0], fields[0])
                except (OSError, IndexError):
                    pass
                entry = selector.get_child()
                self.labeled(page, title, selector)
            else:
                selector = entry = Gtk.Entry(width_chars=24)
                self.labeled(page, title, entry)
            entry.set_text(self.initial.get(key) or "")
            entry.set_width_chars(24)
            selector.set_sensitive(self.initial["keyboard_available"])
            self.keyboard_widgets[key] = (entry, Gtk.Entry.get_text)
        for key, title, maximum in [("repeat_rate", tr("Repeat rate (keys/s)"), 200),
                                    ("repeat_delay", tr("Repeat delay (ms)"), 5000)]:
            spin = Gtk.SpinButton.new_with_range(0, maximum, 1)
            spin.set_value(self.initial[key])
            self.keyboard_widgets[key] = (spin, Gtk.SpinButton.get_value_as_int)
            self.labeled(page, title, spin)
        lock = Gtk.ComboBoxText()
        for key, title in [("system", tr("System default")), ("on", tr("On")), ("off", tr("Off"))]:
            lock.append(key, title)
        lock.set_active_id({None: "system", True: "on", False: "off"}[self.initial["numlock"]])
        self.keyboard_widgets["numlock"] = (lock, lambda box: {"system": None, "on": True, "off": False}[box.get_active_id()])
        self.labeled(page, "Num Lock", lock)
        for widget, _read in self.keyboard_widgets.values():
            widget.set_sensitive(self.initial["keyboard_available"])
        if not self.initial["keyboard_available"]:
            page.append(Gtk.Label(label=tr("Keyboard hardware settings require River 0.5 or later."), xalign=0))
        page.append(Gtk.Entry(placeholder_text=tr("Type here to test the current layout")))
        self.footer(page, "keyboard", self.apply_keyboard)

    def build_shortcuts(self, page):
        self.search = Gtk.SearchEntry(placeholder_text=tr("Search shortcuts"))
        self.search.connect("changed", lambda _entry: self.refresh_bindings())
        page.append(self.search)
        self.shortcuts = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE, show_separators=True)
        self.shortcut_scroll = Gtk.ScrolledWindow(
            hscrollbar_policy=Gtk.PolicyType.NEVER, vexpand=True, min_content_height=120,
        )
        self.shortcut_scroll.set_child(self.shortcuts)
        page.append(self.shortcut_scroll)
        self.footer(page, "shortcuts", self.apply_shortcuts)
        self.refresh_bindings()

    def update_bindings(self, bindings):
        if bindings == self.initial["bindings"]:
            return
        previous = dict(self.initial["bindings"])
        self.binding_edits = {
            key: self.binding_edits[key] for key, action in bindings
            if key in self.binding_edits and previous.get(key) == action
        }
        self.initial["bindings"] = bindings
        self.refresh_bindings()

    def refresh_bindings(self):
        while child := self.shortcuts.get_first_child():
            self.shortcuts.remove(child)
        query = self.search.get_text().strip().casefold()
        bindings = self.initial["bindings"]
        for old, action in sorted(bindings, key=lambda binding: (binding[1], binding[0])):
            current = self.binding_edits.get(old, old)
            if query not in f"{old} {current} {action}".casefold():
                continue
            row = Gtk.Box(spacing=16, margin_top=4, margin_bottom=4, margin_end=8)
            field = Gtk.Entry(
                text=current, width_chars=24, valign=Gtk.Align.CENTER,
                tooltip_text=tr("Example: Super+Shift+Left"),
            )
            field.connect("changed", self.edit_binding, old)
            row.append(field)
            row.append(Gtk.Label(label=action, xalign=0, hexpand=True,
                                 wrap=True, wrap_mode=Pango.WrapMode.WORD_CHAR))
            self.shortcuts.append(row)
        if self.shortcuts.get_first_child() is None:
            message = (tr("No matching shortcuts") if bindings
                       else tr("No active shortcuts"))
            self.shortcuts.append(Gtk.Label(label=message, xalign=0, margin_top=8))

    def edit_binding(self, field, old):
        new = field.get_text().strip()
        if new == old:
            self.binding_edits.pop(old, None)
        else:
            self.binding_edits[old] = new

    def apply_keyboard(self):
        changes = {}
        for key, (widget, read) in self.keyboard_widgets.items():
            if self.initial["keyboard_available"]:
                current = read(widget)
                old = self.initial[key]
                if current != ("" if old is None and isinstance(current, str) else old):
                    changes[key] = current
        self.apply("keyboard", changes)

    def apply_shortcuts(self):
        changes = {"bindings": list(self.binding_edits.items())} if self.binding_edits else {}
        if changes:
            self.shortcuts.set_sensitive(False)
        self.apply("shortcuts", changes)


def main():
    initial = json.loads(sys.stdin.readline())
    TRANSLATIONS.update(initial.pop("translations", {}))
    app = Gtk.Application(application_id="io.github.backspec3.KawaraWM.Settings",
                          flags=Gio.ApplicationFlags.NON_UNIQUE)
    startup_failed = False

    def activate(application):
        nonlocal startup_failed
        try:
            settings = Settings(application, initial)
        except Exception:
            traceback.print_exc()
            startup_failed = True
            application.quit()
            return

        def read():
            for line in sys.stdin:
                GLib.idle_add(settings.response, json.loads(line))
            GLib.idle_add(application.quit)
        threading.Thread(target=read, daemon=True).start()
    app.connect("activate", activate)
    status = app.run(None)
    return status or int(startup_failed)


if __name__ == "__main__":
    sys.exit(main())
