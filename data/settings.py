"""GTK settings window. The running window manager owns and validates config changes."""
import json
import locale
import os
import re
import subprocess
import sys
import threading
from pathlib import Path

import gi

gi.require_version("Gtk", "4.0")
from gi.repository import Gio, GLib, Gtk, Pango

JAPANESE = locale.getlocale()[0] and locale.getlocale()[0].startswith("ja")


def tr(en, ja):
    return ja if JAPANESE else en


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


class Settings:
    def __init__(self, app, initial):
        self.initial = initial
        self.wallpaper_dialog = None
        self.font_pattern = None
        self.audio_refreshing = False
        self.audio_updating = False
        self.audio_timers = {}
        self.audio_widgets = {}
        self.binding_edits = {}
        self.status = {}
        self.apply_buttons = {}
        self.window = Gtk.ApplicationWindow(application=app, title=tr("KawaraWM Settings", "KawaraWM 設定"))
        self.window.set_default_size(670, 550)
        self.window.connect("close-request", self.close)
        self.window.set_titlebar(Gtk.HeaderBar())
        self.notebook = Gtk.Notebook()
        self.notebook.set_margin_top(12)
        self.notebook.set_margin_bottom(12)
        self.notebook.set_margin_start(12)
        self.notebook.set_margin_end(12)
        self.window.set_child(self.notebook)
        self.pages = {}
        for name, title, build in [
            ("wallpaper", tr("Wallpaper", "壁紙"), self.wallpaper),
            ("font", tr("Font", "フォント"), self.font),
            ("sound", tr("Sound", "サウンド"), self.sound),
            ("keyboard", tr("Keyboard", "キーボード"), self.keyboard),
            ("shortcuts", tr("Shortcuts", "ショートカット"), self.build_shortcuts),
        ]:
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
            self.notebook.set_current_page(self.pages[page])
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

    def close(self, _window):
        if self.wallpaper_dialog is not None:
            self.wallpaper_dialog.destroy()
            self.wallpaper_dialog = None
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
            button = self.button(tr("Apply", "適用"), apply)
            button.add_css_class("suggested-action")
            self.apply_buttons[page] = button
            row.append(button)
        box.append(row)

    def apply(self, page, changes):
        if not changes:
            self.status[page].set_label(tr("No changes", "変更はありません"))
            return
        self.apply_buttons[page].set_sensitive(False)
        send("apply", page=page, changes=changes)

    def response(self, response):
        if "bindings" in response:
            self.update_bindings(response["bindings"])
        if "show" in response:
            self.show(response["show"])
            return False
        if "page" not in response:
            return False
        page = response["page"]
        if response.get("saved") or response.get("apply"):
            self.apply_buttons[page].set_sensitive(True)
            if page == "shortcuts":
                self.shortcuts.set_sensitive(True)
        if response.get("error"):
            self.status[page].set_label(response["error"])
        elif response.get("saved"):
            if page == "shortcuts":
                self.binding_edits.clear()
                self.initial["bindings"] = response["settings"]["bindings"]
                self.refresh_bindings()
            else:
                self.update_bindings(response["settings"]["bindings"])
            self.initial.update(response["settings"])
            self.status[page].set_label(tr("Saved and applied", "保存して適用しました"))
            if page == "font":
                self.font_pattern = None
                self.font_current.set_label(self.initial.get("font") or tr("System default", "システム既定"))
        else:
            self.status[page].set_label("")
        return False

    def wallpaper(self, page):
        self.wallpaper_path = self.initial.get("wallpaper") or ""
        self.wallpaper_label = Gtk.Label(label=self.wallpaper_path or tr("Built-in wallpaper", "標準の壁紙"),
                                         xalign=0, wrap=True, selectable=True)
        page.append(self.wallpaper_label)
        self.picture = Gtk.Picture(can_shrink=True, vexpand=True)
        self.picture.set_size_request(1, 190)
        if self.wallpaper_path:
            self.picture.set_filename(self.wallpaper_path)
        page.append(self.picture)
        buttons = Gtk.Box(spacing=10)
        buttons.append(self.button(tr("Choose image…", "画像を選ぶ…"), self.choose_wallpaper))
        buttons.append(self.button(tr("Use built-in wallpaper", "標準の壁紙"), lambda: self.set_wallpaper("")))
        page.append(buttons)
        self.wallpaper_mode = Gtk.ComboBoxText()
        for key, title in [("fill", tr("Fill", "画面いっぱい")), ("fit", tr("Fit", "全体を表示")),
                           ("stretch", tr("Stretch", "引き伸ばす")), ("center", tr("Center", "中央"))]:
            self.wallpaper_mode.append(key, title)
        self.wallpaper_mode.set_active_id(self.initial["wallpaper_mode"])
        self.labeled(page, tr("Image placement", "表示方法"), self.wallpaper_mode)
        preview = Gtk.Box(spacing=8)
        preview.append(self.button(tr("Preview on desktop", "デスクトップでプレビュー"),
                                   lambda: send("preview", path=self.wallpaper_path, mode=self.wallpaper_mode.get_active_id())))
        preview.append(self.button(tr("Cancel preview", "プレビューを終了"), lambda: send("cancel_preview")))
        page.append(preview)
        self.footer(page, "wallpaper", self.apply_wallpaper)

    def choose_wallpaper(self):
        if self.wallpaper_dialog is not None:
            return
        dialog = Gtk.FileChooserNative.new(tr("Choose wallpaper", "壁紙を選ぶ"), self.window,
                                           Gtk.FileChooserAction.OPEN, None, None)
        images = Gtk.FileFilter(name=tr("PNG and JPEG images", "PNG・JPEG画像"))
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
        self.wallpaper_label.set_label(path or tr("Built-in wallpaper", "標準の壁紙"))
        self.picture.set_filename(path or None)

    def apply_wallpaper(self):
        self.apply("wallpaper", {key: value for key, value in {
            "wallpaper": self.wallpaper_path, "wallpaper_mode": self.wallpaper_mode.get_active_id(),
        }.items() if value != (self.initial[key] or "")})

    def font(self, page):
        self.font_current = Gtk.Label(label=self.initial.get("font") or tr("System default", "システム既定"),
                                      wrap=True, xalign=0)
        page.append(self.font_current)
        chooser = Gtk.FontButton(use_font=True)
        chooser.set_level(Gtk.FontChooserLevel.STYLE)
        self.labeled(page, tr("Panel and launcher", "パネルとランチャー"), chooser)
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
        default = self.button(tr("Use system default", "システム既定に戻す"), reset)
        page.append(default)
        self.footer(page, "font", lambda: self.apply("font", {} if self.font_pattern is None else {"font": self.font_pattern}))
        if self.initial["font_override"]:
            for widget in (chooser, default, self.apply_buttons["font"]):
                widget.set_sensitive(False)
            self.status["font"].set_label(tr("KAWARAWM_FONT is set", "KAWARAWM_FONT が指定されています"))

    def sound(self, page):
        for target, title in [("SINK", tr("Output", "出力")), ("SOURCE", tr("Input", "入力"))]:
            device = Gtk.ComboBoxText(hexpand=True)
            self.labeled(page, title, device)
            volume = Gtk.Scale.new_with_range(Gtk.Orientation.HORIZONTAL, 0, 100, 1)
            volume.set_hexpand(True)
            volume.set_draw_value(True)
            mute = Gtk.CheckButton(label=tr("Mute", "ミュート"))
            line = Gtk.Box(spacing=14)
            line.append(volume)
            line.append(mute)
            page.append(line)
            self.audio_widgets[target] = (device, volume, mute)
            device.connect("changed", self.select_device)
            volume.connect("value-changed", self.set_volume, target)
            mute.connect("toggled", self.mute, target)
        page.append(self.button(tr("Open detailed sound settings…", "詳細なサウンド設定…"),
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
        for key, title in [("layout", tr("Layouts (e.g. jp,us)", "配列（例 jp,us）")),
                           ("variant", tr("Variant", "バリアント")), ("options", tr("Options", "オプション"))]:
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
        for key, title, maximum in [("repeat_rate", tr("Repeat rate (keys/s)", "キーリピート（回/秒）"), 200),
                                    ("repeat_delay", tr("Repeat delay (ms)", "リピート開始（ミリ秒）"), 5000)]:
            spin = Gtk.SpinButton.new_with_range(0, maximum, 1)
            spin.set_value(self.initial[key])
            self.keyboard_widgets[key] = (spin, Gtk.SpinButton.get_value_as_int)
            self.labeled(page, title, spin)
        lock = Gtk.ComboBoxText()
        for key, title in [("system", tr("System default", "システム既定")), ("on", tr("On", "オン")), ("off", tr("Off", "オフ"))]:
            lock.append(key, title)
        lock.set_active_id({None: "system", True: "on", False: "off"}[self.initial["numlock"]])
        self.keyboard_widgets["numlock"] = (lock, lambda box: {"system": None, "on": True, "off": False}[box.get_active_id()])
        self.labeled(page, "Num Lock", lock)
        for widget, _read in self.keyboard_widgets.values():
            widget.set_sensitive(self.initial["keyboard_available"])
        if not self.initial["keyboard_available"]:
            page.append(Gtk.Label(label=tr("Keyboard hardware settings require River 0.5 or later.", "キー配列などの変更には River 0.5 以降が必要です。"), xalign=0))
        page.append(Gtk.Entry(placeholder_text=tr("Type here to test the current layout", "ここで現在の配列を試せます")))
        self.footer(page, "keyboard", self.apply_keyboard)

    def build_shortcuts(self, page):
        self.search = Gtk.SearchEntry(placeholder_text=tr("Search shortcuts", "ショートカットを検索"))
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
                tooltip_text=tr("Example: Super+Shift+Left", "例：Super+Shift+Left"),
            )
            field.connect("changed", self.edit_binding, old)
            row.append(field)
            row.append(Gtk.Label(label=action, xalign=0, hexpand=True,
                                 wrap=True, wrap_mode=Pango.WrapMode.WORD_CHAR))
            self.shortcuts.append(row)
        if self.shortcuts.get_first_child() is None:
            message = (tr("No matching shortcuts", "一致するショートカットがありません") if bindings
                       else tr("No active shortcuts", "有効なショートカットがありません"))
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
    app = Gtk.Application(application_id="io.github.backspec3.KawaraWM.Settings",
                          flags=Gio.ApplicationFlags.NON_UNIQUE)
    def activate(application):
        settings = Settings(application, initial)
        def read():
            for line in sys.stdin:
                GLib.idle_add(settings.response, json.loads(line))
            GLib.idle_add(application.quit)
        threading.Thread(target=read, daemon=True).start()
    app.connect("activate", activate)
    return app.run(None)


if __name__ == "__main__":
    sys.exit(main())
