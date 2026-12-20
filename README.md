# KawaraWM

[English](README.en.md) | 日本語

> **開発中（アルファ版）です。** 設定項目や動作は予告なく変わることがあります。開発は Bazzite（Fedora 系）で行っていて、Arch 系と Ubuntu 系の手順はまだ実機で確かめていません。不具合や手順の誤りは [Issue](https://github.com/backspec3/kawara-wm/issues) で教えてください。サポートやバージョン間の互換性は保証しません。作者は社会人で、空いた時間に開発しているため、Issue への返事や修正に時間がかかることがあります。

KawaraWM は River 0.4系・0.5系で動く Rust 製のタイル型ウィンドウマネージャーです。起動すると各ディスプレイに壁紙とパネルが表示されます。パネルには、アプリ一覧、端末、プロジェクト番号、開いている窓の一覧、トレイ、クイック設定、バッテリー、時計、電源ボタンが並びます。

ディスプレイはすべて同じプロジェクトを表示します。起動時はプロジェクト1です。通常の窓はプロジェクト・ディスプレイごとに開いた順に自動配置されます。配置は「格子」「メイン＋スタック」「1 枚ずつ表示」から選べます。窓を開閉したり、別のプロジェクトやディスプレイへ送ったりすると、自動で並び直します。

ダイアログは親ウィンドウと同じプロジェクト・ディスプレイで、親の上に重ねて表示します。プロジェクトを切り替えてもアプリは起動したままで、戻るとそのプロジェクトの窓とフォーカスが復元されます。

## 起動

ビルドには Rust と Cargo が必要です。実行には River、D-Bus のセッション用コマンド、Fontconfig とフォント、アプリ起動用の `gio`、ディスプレイ設定用の `wlr-randr` と `wdisplays` を使います。端末は `foot` など、インストール済みのものを自動で選びます。X11 アプリも使う場合は Xwayland をインストールします。

現在の Wayland デスクトップ内で起動する場合は、プロジェクトのルートで次を実行します。初回はリリースビルドを行います。

```sh
./scripts/start-desktop --nested
```

仮想出力を２つ作る場合は `WLR_WL_OUTPUTS=2 ./scripts/start-desktop --nested` を実行します。ネスト環境でホストがショートカットを処理する場合も、パネルのボタンを使えます。

River をホストにインストールした環境では、テキストコンソール（TTY）にログインして直接起動できます。

```sh
./scripts/start-desktop --native
```

### インストールとログイン画面からの起動

```sh
./scripts/install                 # ~/.local にインストール（root 不要）
sudo ./scripts/install /usr/local # ログイン画面（GDM・SDDM など）に「KawaraWM」を追加
./scripts/install --uninstall     # 削除
```

`/usr/local` にインストールする場合は、先に自分のユーザーで `cargo build --release --locked` を実行してください。インストール後は TTY から `kawarawm-session` でも起動できます。ログイン画面から起動した場合は、ログインシェルの `PATH` を読み込むため、`~/.local/bin` や Homebrew にあるアプリも起動できます。

### Arch 系（Arch Linux・CachyOS・EndeavourOS など）

River 0.5 系は公式リポジトリ（extra）にあります。必要なパッケージを入れ、自分のユーザーでビルドしてからインストールします。

```sh
sudo pacman -S --needed git rust river foot fontconfig noto-fonts noto-fonts-cjk \
    glib2 dbus wlr-randr wdisplays python-gobject gtk4 xorg-xwayland
git clone https://github.com/backspec3/kawara-wm.git
cd kawara-wm
cargo build --release --locked
sudo ./scripts/install /usr/local
```

ログアウトして、ログイン画面で「KawaraWM」を選びます。画面ロック、スクリーンショット、画面共有、管理者パスワードの確認も使う場合は、次も入れます。

```sh
sudo pacman -S --needed hyprlock grim slurp xdg-desktop-portal-wlr xdg-desktop-portal-gtk polkit-gnome
```

更新するときは、`git pull` のあと `cargo build --release --locked` と `sudo ./scripts/install /usr/local` をもう一度実行します。

pacman のパッケージとして入れることもできます。`packaging/arch` の PKGBUILD は GitHub の最新の `main` をビルドして `/usr` に入れ、ポータルと Xwayland も一緒に入れます。

```sh
cd packaging/arch
makepkg -si
```

更新するときは、そこでもう一度 `makepkg -si` を実行します。削除は `sudo pacman -R kawarawm-git` です。

### Ubuntu 系（Ubuntu・Linux Mint・Pop!_OS など）

Ubuntu の公式リポジトリには River がありません。River 0.5 系は [River のリポジトリ](https://codeberg.org/river/river) の手順に従ってソースからビルドし、`river -version` で確認してください。Rust はリポジトリの `cargo` が古い場合があるため、[rustup](https://rustup.rs) で入れます。

```sh
sudo apt install git build-essential curl foot fontconfig fonts-noto-core fonts-noto-cjk \
    libglib2.0-bin dbus wlr-randr wdisplays python3-gi gir1.2-gtk-4.0 xwayland
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
git clone https://github.com/backspec3/kawara-wm.git
cd kawara-wm
cargo build --release --locked
sudo ./scripts/install /usr/local
```

任意のツールは次のパッケージで入れます。

```sh
sudo apt install grim slurp xdg-desktop-portal-wlr xdg-desktop-portal-gtk policykit-1-gnome
```

画面ロックを使う場合は、Ubuntu 26.04 LTS 以降で `sudo apt install hyprlock` を実行してください。 [Ubuntu のパッケージ情報](https://packages.ubuntu.com/resolute/hyprlock)

更新するときは、`git pull` のあと `cargo build --release --locked` と `sudo ./scripts/install /usr/local` をもう一度実行します。

### Bazziteでネスト起動する場合

River がホストにない場合は、Bazzite の Wayland セッションから Distrobox を使えます。次は Fedora 44 のコンテナでの例です。

```sh
distrobox create --name river-dev --image registry.fedoraproject.org/fedora:44
distrobox enter river-dev
sudo dnf install cargo rustfmt river foot fontconfig google-noto-sans-vf-fonts glib2 dbus-daemon dbus-tools wlr-randr wdisplays
river -version
./scripts/start-desktop --nested
```

### 表示言語と日本語入力

パネル、メニュー、通知、設定画面は、ロケールに合わせて英語か日本語で表示します。アプリ名は KawaraWM の翻訳の有無にかかわらず、ロケールに合った名前を表示します。言語の選び方と翻訳の追加方法は [翻訳](#翻訳) を参照してください。日本語の文字を描画するには Noto Sans JP などの日本語フォントをインストールしてください。

Fedora コンテナで Mozc による日本語入力を使う場合は、次のパッケージをインストールします。

```sh
sudo dnf install glibc-langpack-ja google-noto-sans-jp-fonts fcitx5 fcitx5-mozc fcitx5-gtk3 fcitx5-gtk4 fcitx5-qt6 ptyxis
```

Arch 系では次のパッケージをインストールします。

```sh
sudo pacman -S --needed noto-fonts-cjk fcitx5 fcitx5-mozc fcitx5-gtk fcitx5-qt
```

Ubuntu 系では次のパッケージをインストールします。

```sh
sudo apt install fonts-noto-cjk fcitx5 fcitx5-mozc fcitx5-frontend-gtk3 fcitx5-frontend-gtk4 fcitx5-frontend-qt5
```

```sh
LC_ALL=ja_JP.UTF-8 KAWARAWM_IME=fcitx5 ./scripts/start-desktop --nested
```

Fcitx 5 の設定は `$XDG_CONFIG_HOME/kawarawm/ime/` に保存します。`XDG_CONFIG_HOME` が未設定の場合は `~/.config` を使います。**Ctrl＋Space** で Mozc を有効にすると、対応するアプリや Ptyxis の端末で日本語を入力できます。KawaraWM のアプリ検索欄はキーボードから直接文字を受け取ります。

### 一緒に使うツール

次のツールは必要な機能を使うときだけインストールしてください。ないときは、その操作で案内を表示します。

| 機能 | ツール |
| --- | --- |
| 画面ロック | `hyprlock`（未インストールの場合は `waylock`、`gtklock` の順に検索） |
| ファイルの管理（Super＋E） | ファイルマネージャー（Nautilus・Dolphin・Thunar・Nemo・PCManFM-Qt など）。既定のアプリ（`mimeapps.list` の `inode/directory`）を使い、未設定ならインストール済みのものを探します |
| スクリーンショット | `grim`、範囲選択は `slurp` |
| アプリの画面共有・スクリーンショット | `xdg-desktop-portal-wlr` と `xdg-desktop-portal-gtk` |
| 管理者パスワードの確認 | `polkit-gnome` などの polkit エージェント（自動で起動） |
| Wi-Fi・Bluetooth・音量 | `nmcli`・`bluetoothctl`・`wpctl` |

通知、トレイ、クリップボード履歴、夜間モード、無操作時のロックと画面オフ、キーボードとタッチパッドの設定は KawaraWM が自分で行います。ログイン時には、パスワードを保管するサービス（oo7 または gnome-keyring）と polkit エージェントも起動します。

## 操作

| 操作 | 動作 |
| --- | --- |
| **アプリ** または Super＋Space | アプリ一覧を開く。よく使うアプリ・最近使ったアプリが上に並ぶ。アプリ名を入力して絞り込み、クリックまたは Enter で起動する |
| **>_** または Super＋Enter | 端末を開く |
| Super＋F1 | 有効なショートカットの一覧を開く。キーや動作で検索できる |
| パネルの窓の名前 | その窓にフォーカスする。中クリックで閉じる |
| パネルの窓の名前を右クリック | 最大化／元に戻す、浮かせる／タイルに戻す、別のプロジェクトへ移動、閉じる |
| Super＋←→↑↓ | その方向の窓にフォーカスする。ディスプレイをまたいで移動する |
| Super＋Shift＋←→↑↓ | その方向の窓と場所を入れ替える |
| Super＋Shift＋Enter | フォーカス中の窓をメインの位置に移す |
| Super＋Tab、またはパネルの配置アイコン | 格子 → メイン＋スタック → 1 枚ずつ表示 の順に配置を切り替える |
| Super＋Ctrl＋← / → | メインの窓の幅を狭く / 広くする |
| Super＋Shift＋Space | フォーカス中の窓を浮かせる / タイルに戻す |
| Super＋Alt＋Tab | 現在のプロジェクトの窓を順に切り替える |
| パネルの **1〜9** または Super＋Alt＋1〜9 | 全ディスプレイのプロジェクトを切り替える |
| プロジェクト番号の上で下スクロール、または Super＋Alt＋↓ | 次のプロジェクトへ進む。9 の次は 1 |
| プロジェクト番号の上で上スクロール、または Super＋Alt＋↑ | 前のプロジェクトへ戻る。1 の前は 9 |
| プロジェクト番号を右クリック | 保存、復元、保存して閉じる操作を開く |
| Super＋Alt＋S / O / X | 表示中のプロジェクトを保存 / 復元 / 保存して閉じる |
| Super＋Alt＋Shift＋1〜9 | フォーカス中の窓と関連ダイアログを別のプロジェクトに送る |
| Super＋Alt＋M | フォーカス中の窓と関連ダイアログを次のディスプレイに送る |
| Super＋F | パネルの下まで最大化する。再度押すとタイル配置や元の大きさに戻る |
| Super＋F11 | 全画面表示を切り替える |
| タイル配置の窓をタイトルバーか Super＋左ドラッグで掴んで離す | 離した位置の窓と場所を入れ替える。別のディスプレイの上で離すと、そのディスプレイへ移す |
| 浮かせた窓を Super＋左ドラッグ | 窓を動かす |
| タイル間のすき間を左ドラッグ | 格子とメイン＋スタックで、隣り合う列や、同じ列の上下の窓の比率を変える |
| Super＋Shift＋左ドラッグ | 格子やメイン＋スタックでは、ポインターに近いタイル境界を動かす。浮いている窓では窓の大きさを変える |
| タイトルバーや窓の端をドラッグ | ダイアログと浮かせた窓を動かす・大きさを変える |
| Super＋Q、または窓の上で Super＋右クリック | アプリに通常の閉じる要求を送る |
| Super＋E | ファイルマネージャーでホームフォルダーを開く |
| Super＋L | 画面をロックする |
| Ctrl＋Alt＋Delete、またはパネル右端の電源ボタン | 電源メニュー（ロック・ログアウト・サスペンド・再起動・シャットダウン） |
| 時計、または Super＋N | 通知センター（通知の履歴、通知を表示しない、夜間モード、ディスプレイ設定、設定ファイル） |
| Super＋Shift＋N | 表示中の通知をすべて閉じる |
| Super＋V | クリップボードの履歴 |
| Print / Shift＋Print / Alt＋Print / Super＋Shift＋S | 画面全体 / 範囲 / フォーカス中の窓 / 範囲 のスクリーンショット |
| 音量キー・マイクミュートキー | 音量を変えて画面に表示する |
| 明るさキー | 画面の明るさを変えて画面に表示する |
| 再生・次・前・停止キー | 再生中のメディアプレーヤーを操作する |
| Super＋Alt＋N | 夜間モードを切り替える |
| パネルのゲームパッドのアイコン、または Super＋Alt＋G | ゲームモードを始める（確認あり）／終える |
| パネルの Android アイコン | 左クリックで専用プロジェクトと元のプロジェクトを切り替える。右クリックから **ウィンドウで開く** を選べる |
| Super＋Alt＋Space、またはパネルの配列表示 | キー配列を切り替える（2 つ以上設定した場合） |
| Super＋Alt＋R | 設定ファイルを再読み込みする |

`Super` は Windows ロゴキーです。キー割り当ては設定ファイルで変えられます。出力の接続を解除すると、その出力の窓は残っている出力に移ります。

XWayland（X11）で動くアプリは、タイトルバーや窓の端をドラッグしても動きません。distrobox の中の Electron アプリなどが当てはまります。River がこうしたアプリからの移動・リサイズの要求を受け付けないためです。Super＋左ドラッグで動かし、Super＋Shift＋左ドラッグで大きさを変えてください。

プロジェクトを切り替えると、窓が短くスライドしながら手前と奥を入れ替えます。番号を直接選ぶと、1〜9 の輪の上で近い方向に動きます。全画面表示の窓があるプロジェクトとの切り替えは即時です。

## パネル

- **窓の一覧**: 表示中のプロジェクトの窓をタイトルで並べます。フォーカス中の窓は下線で示します。
- **プロジェクト番号**: 窓があるプロジェクトは枠付きで表示します。別のプロジェクトのアプリから通知が届くと、番号の下に印が付きます。
- **トレイ**: StatusNotifierItem に対応したアプリ（`nm-applet --indicator`、Steam、Discord など）のアイコンを表示します。左クリックで開き、右クリックでメニュー、中クリックで副動作を行います。PNG のアイコンだけを表示し、SVG だけのアイコンは頭文字で表示します。
- **バッテリー**: ノート PC では残量と充電中を表示します。クリックで電源メニューを開きます。
- **時計**: 未読の通知があると点が付き、夜間モード中は橙色の点が付きます。

## ゲームモード

パネルのゲームパッドのアイコン、Super＋Alt＋G、または通知センターの **ゲームモード** から始めます。確認のあと、Steam・ゲームの窓・ゲームランチャー（Heroic、Lutris）以外の窓があるプロジェクトをすべて保存し、そのアプリに通常の終了を求めます。未保存の文書の確認は各アプリに任せます。そのあとゲーム用のプロジェクト（既定は 9）を表示します。ゲームモード中に開いた窓はタイル化せず、アプリが決めた大きさで浮かせて開きます（タイルの大きさを指定すると起動しないゲームがあるためです）。

ゲームモードを終えても、閉じたプロジェクトは閉じたままです。必要なときにプロジェクト番号を右クリックし、**保存したプロジェクトを復元** で開き直します。

Steam のゲームの窓（`steam_app_*`）は、ゲームモードでなくてもゲーム用のプロジェクトに置かれ、そのプロジェクトに切り替わります。フレンドリストや設定など Steam の小さな窓は浮かせて開きます。閉じない窓やゲーム用のプロジェクトは設定ファイルの `[game_mode]` で変えられます。

## Android モード

**設定 → Android** で **Waydroid をインストールして Android モードを追加** を押すと、管理者認証を経て Waydroid 本体と Android イメージを導入します。CachyOS・Arch 系、通常版 Fedora、設定済みのリポジトリから Waydroid を取得できる Debian・Ubuntu 系に対応しています。**Ubuntu 22.04・24.04・26.04 LTS** でパッケージが見つからない場合は、確認後に署名付きの公式 Waydroid リポジトリを追加し、そのまま導入します。セットアップ済みなら **既存の Waydroid を使う** を選べます。Fedora Atomic や Bazzite ではホスト側で Waydroid を準備します。 [Waydroid の環境別導入手順](https://docs.waydro.id/usage/install-on-desktops)

追加すると、パネルのゲームパッドの右隣に Android アイコンが表示されます。

- **左クリック**で、専用プロジェクト（既定は 8）に Android のホーム画面を表示します。もう一度左クリックすると、操作していたプロジェクトに戻ります。ウィンドウ表示で開いていた Android の窓も、専用表示に切り替える前にその窓があったプロジェクトに戻ります。
- **右クリック → ウィンドウで開く**で、Android のホーム画面を Linux アプリと同じプロジェクトに並べます。専用表示中に選ぶと、元のプロジェクトへ Android の窓を移します。**設定 → Android → ウィンドウで開く**からも同じ操作ができます。
- **別のプロジェクトへ移動**するには、パネルの Waydroid のウィンドウ項目を右クリックして移動先を選ぶか、Waydroid にフォーカスして **Super＋Alt＋Shift＋1〜9** を押します。専用表示から送ると、移動先のプロジェクトで通常のウィンドウとして表示されます。
- **別のモニターへ移動**するには、**Alt＋左ドラッグ**で Waydroid を掴み、移動先のモニターで離します。専用表示は続き、最大化・全画面は移動先の画面サイズに合わせます。最大化・全画面の窓を同じモニターで離すと、元の位置とサイズに戻ります。**Super＋Alt＋M** でも次のモニターへ送れます。浮いた窓の大きさは **Alt＋Shift＋左ドラッグ**で調整できます。

表示を切り替えても、Linux アプリと Android セッションは開いたままです。専用表示は通知センターからも切り替えられます。キーを割り当てるには `[bindings]` に `"Super+Alt+A" = "android-mode"` などを追加します。**設定 → Android** から Android の停止や KawaraWM 連携の無効化もできます。

初回導入では **Google Play ストアを含める** と **Linux と同じ表示言語を使う** が既定で選ばれます。日本語の Linux セッションでは、新規イメージの初期言語に日本語を指定します。あとから **Android の言語設定を開く** で変更できます。アプリは **Play ストア**、または Android 起動中に **設定 → Android → APK をインストール…** から追加できます。既存の標準イメージを切り替える場合は、Android を停止し、**Google Play 付きイメージに切り替え…** から Waydroid を開き、**Android with Google Apps** を選びます。Play Protect の認証を求められた場合は、設定画面から公式手順を開けます。 [Waydroid の Play Protect 認証手順](https://docs.waydro.id/faq/google-play-certification)

初回起動後は、Android の IPv4 アドレス取得、DNS 名前解決、外部 HTTPS を確認します。起動中は **Android の接続を確認** から再確認できます。Linux 側の接続が正常で、UFW または firewalld が有効な環境では、Android 側に接続トラブルがあると **Waydroid の通信を許可…** が表示されます。内容を確認して適用すると、Waydroid 用のルールを保存して再確認します。 [Waydroid のネットワーク設定](https://docs.waydro.id/debugging/networking-issues)

Bazzite ＋ Distrobox でネスト起動する場合は、ホストから River の Wayland ソケットに接続できることが必要です。導入環境ごとの方針は [Android モードの設計](docs/android-mode.md) を参照してください。

## 通知

KawaraWM は通知サーバー（`org.freedesktop.Notifications`）として動き、通知を画面右上に表示します。クリックするとアプリの既定の動作を行い、× で閉じます。ボタン付きの通知はボタンも表示します。緊急の通知は自動では消えません。

通知センターで「通知を表示しない」をオンにすると、緊急以外の通知は履歴にだけ残ります。

## 画面ロックと電源

既定のロック画面は hyprlock で表示します。KawaraWM が壁紙をぼかして暗くし、hyprlock 用の設定を自動生成します。自分の hyprlock 設定を使う場合は、KawaraWM の設定ファイルで `[commands]` の `lock = "hyprlock"` を指定します。以前のロックコマンドを明示的に設定していた場合は、その行を削除すると新しい既定の設定に切り替わります。 [hyprlock の設定リファレンス](https://wiki.hypr.land/hypr-ecosystem/user/hyprlock/)

- 一定時間操作がないと画面をロックし、さらに時間がたつと画面を消します。全画面表示の窓がある間と、アプリが `org.freedesktop.ScreenSaver` で抑止している間は行いません。
- サスペンドの前に画面をロックします（logind を使います）。`loginctl lock-session` でもロックできます。
- 電源メニューのログアウト・再起動・シャットダウンは確認してから実行します。

## クリップボード履歴

コピーしたテキストを最大 50 件記録します。Super＋V で一覧を開き、選ぶと再びコピーされます。パスワードマネージャーが秘密として渡したテキストは記録しません。履歴はメモリーにだけあり、ログアウトすると消えます。

スクリーンショットは `~/Pictures/Screenshots`（`XDG_PICTURES_DIR` に従います）に保存し、画像をクリップボードにもコピーします。通知をクリックすると画像を開きます。

## ウェブアプリ（PWA）

Chrome・Chromium 系ブラウザーでウェブアプリをインストールし、ブラウザーがアプリ一覧に登録すると、KawaraWM のランチャー（**Super＋Space**）にアプリ名とアイコンが表示されます。PWA の行には、ブラウザーのプロファイルと、開いているプロジェクトが表示されます。

- **Enter または左クリック**で、表示中のプロジェクトにある同じ PWA を手前に出します。そこに窓がなければ、登録したブラウザーに起動を依頼します。
- **Shift＋Enter または右クリック**で、別のプロジェクトにある同じ PWA を手前に出します。複数のプロジェクトに開いているときは、最後に手前に出した窓に移ります。
- **プロジェクトの保存と復元**では、登録済みのウェブアプリとブラウザープロファイルを識別します。足りない窓は同じ登録から起動します。

Flatpak 版も、ブラウザーがデスクトップへの登録を完了すると一覧に表示されます。Chrome のパッケージが登録時に権限を求める場合、対象は `~/.local/share/applications` と `~/.local/share/icons` です。[Flextop の仕様](https://github.com/refi64/flextop#readme)

窓の再利用と配置の復元には、ブラウザーで PWA を独立したウィンドウとして開く設定が必要です。旧式のウィンドウ識別子からは、同じ PWA の登録が一つの場合にプロファイルを特定できます。

## プロジェクトセッション

プロジェクト番号を右クリックし、**配置を保存** でアプリ、タイル順、モニター、最大化・全画面の状態、最後のフォーカスを保存します。**保存してウィンドウを閉じる** は保存に成功してから、アプリに通常のウィンドウ終了を要求します。作業中の文書の確認は各アプリに任せます。

ドラッグで調整したタイルの比率は、プロジェクト・モニター・配置方式・タイル数ごとに保持します。**配置を保存**すると、次回のプロジェクト復元にも比率が引き継がれます。

**保存したプロジェクトを復元** で、開いている同じアプリの窓を再利用し、足りない窓のアプリを起動します。KawaraWM を再起動したあとも、同じ操作で復元できます。保存時のモニターが外れている場合は、接続中のモニターにタイル配置します。

保存先は `$XDG_STATE_HOME/kawarawm/project-N.json` です。未設定の場合は `~/.local/state/kawarawm/` を使います。ウィンドウの識別情報や起動方法がないアプリ、複数ウィンドウの起動要求に応えないアプリは、復元結果に未復元として表示されます。ファイル、ブラウザーのタブ、端末内のコマンドは各アプリの復元機能に依存します。

### 自動保存とログイン時の復元

すべてのプロジェクトの配置は、窓を開く・閉じる・動かすなどの変化があると、その 30 秒後に自動で保存します。その間の変化はまとめて保存し、変化がない間は何もしません。パネルの電源メニューからログアウト・再起動・シャットダウンを選んだときは、その時点の配置を保存します。保存先は `$XDG_STATE_HOME/kawarawm/autosave.json` で、**配置を保存** で保存したプロジェクトとは別のファイルです。

設定ファイルの `[session]` に `restore_on_login = true` と書くと、ログイン時に前回の窓を開き直します。窓のあったプロジェクトを順に復元し、最後に前回表示していたプロジェクトに切り替えます。既定では復元しません。設定画面の **セッション** ページでも切り替えられます。KawaraWM が異常終了して起動し直した場合は、これとは関係なく窓の位置を元に戻します。

## クイック設定

- **Wi-Fi** は NetworkManager の `nmcli` でオン・オフ、ネットワークの再検索と接続を行います。新しい暗号化ネットワークでは端末にパスワード入力を表示します。詳細設定には `nm-connection-editor` を使います。
- **Bluetooth** は BlueZ の `bluetoothctl` でオン・オフと、ペアリング済み機器の接続・切断を行います。新規ペアリングは Blueman の `blueman-manager` で行います。
- **音量** は WirePlumber の `wpctl` で、音量スライダー、ミュート、既定の出力先の切り替えを操作できます。スライダーは左右キーでも調整できます。アプリごとの音量は `pavucontrol` で調整します。

設定アプリは個別にインストールできます。Distrobox から起動する場合は、使うコマンドをコンテナ内にもインストールし、ホストのシステム D-Bus や PipeWire にアクセスできる状態で起動してください。

## 設定

パネルの歯車または **Super＋,** で **KawaraWM 設定**を開きます。デスクトップを右クリックして **壁紙を変更…** を選ぶと、壁紙ページを直接開けます。設定画面には Python 3、PyGObject、GTK 4 が必要です。

- **壁紙**：PNG・JPEG を選択し、表示方法を指定してデスクトップ上でプレビューできます。適用で保存し、プレビューだけの場合は終了時に元に戻ります。パネルとメニューの配色（ダーク・ライト）もここで選べます。
- **ディスプレイ**：通知センターの **ディスプレイ設定…** からも開けます。接続中のディスプレイをプレビュー上でドラッグして並べ、解像度とリフレッシュレート、倍率、回転、位置、オン・オフを変更できます。**適用** で設定ファイルの `[[output]]` に保存し、すべてのディスプレイをまとめて `wlr-randr` で反映します。15 秒以内に **維持する** を押さないと元に戻ります。**詳細なディスプレイ設定…** は `[commands]` の `display_settings`（既定は `wdisplays`）を開きます。
  - **プライマリーディスプレイ** は新しいウィンドウの既定の配置先です。**ゲームの起動先** はゲームモードのオン・オフにかかわらず、既定では `steam_app_*` と `gamescope*` のウィンドウに適用されます。ほかのゲームは `[game_mode]` の `app_ids` に追加できます。**自動** を選ぶか、指定したディスプレイが使えない場合は、通常の配置先に開きます。個別の `[[rule]]` の `output` が優先されます。
- **フォント**：インストール済みのフォントからパネルとランチャーの書体を選べます。プレビューで日本語も確認できます。
- **サウンド**：入出力先、音量、ミュートを操作すると即時反映します。詳細設定は `pavucontrol` で開きます。
- **キーボード**：配列、Num Lock、リピートを編集できます。入力デバイス設定には対応する River 0.5 系が必要です。
- **ショートカット**：Super＋F1 で直接開けます。有効なキーと動作を一覧で確認・検索できます。キーを編集して **適用** を押すと設定に保存されます。River 0.4 系でも使えます。

設定ファイルは `$XDG_CONFIG_HOME/kawarawm/config.toml`（通常は `~/.config/kawarawm/config.toml`）です。通知センターの **設定ファイルを編集…** を選ぶと、説明付きの見本を作って開きます。見本は [data/config.toml](data/config.toml) にもあります。保存すると自動で読み込み直します。Super＋Alt＋R でも再読み込みできます。書き方に誤りがあると通知で知らせます。保存時の自動の読み込みでは、直すまで今の設定のまま動きます。Super＋Alt＋R やログイン時に誤りがあると、既定値で動きます。

主な項目:

| セクション | 内容 |
| --- | --- |
| `autostart` | ログイン時に起動するコマンドの一覧。`~/.config/autostart` などの XDG 自動起動にも対応します |
| `[general]` | 端末、ファイルマネージャー、アニメーション、既定の配置、窓の間隔、メインの幅、12 時間表示 |
| `[appearance]` | 配色（`theme = "dark"` または `"light"`）、フォント、壁紙（PNG・JPEG）と表示方法、枠の太さと色、カーソルテーマ |
| `[keyboard]` | キー配列（`"jp,us"` のように複数可）、オプション、キーリピート、NumLock。配列を書かなければ、システムの配列（`localectl` で設定したもの）を使います |
| `[touchpad]`・`[mouse]` | タップ、ナチュラルスクロール、入力中の無効化、加速、クリック方法、スクロール速度 |
| `[idle]` | ロックまでと画面オフまでの秒数、サスペンド前のロック |
| `[night_light]` | 夜間モードの時間帯と色温度 |
| `[display]` | プライマリーディスプレイ（`primary`） |
| `[game_mode]` | ゲーム用のプロジェクト、起動先（`output`）、起動先を適用するアプリ ID（`app_ids`）、ゲームモードで閉じない窓、Steam のルール |
| `[android_mode]` | Waydroid 連携の有効化と Android 用のプロジェクト |
| `[session]` | ログイン時に前回の窓を開き直すか（`restore_on_login`） |
| `[commands]` | ロック、polkit エージェント、ディスプレイ設定、スクリーンショットの保存先、バックライト |
| `[bindings]` | キー割り当て。`"Super+B" = "spawn firefox"` や `"Super+D" = "files ~/Downloads"` のように書き、`"none"` で無効にします |
| `[[rule]]` | 窓ごとのルール。`app_id`・`title`（`*` が使えます）で選び、プロジェクト、ディスプレイ、浮かせる、最大化、全画面、大きさを指定します |
| `[[output]]` | ディスプレイのオン・オフ、解像度・倍率・位置・回転。`wlr-randr` で適用します。設定画面のディスプレイページでも編集できます |

環境変数 `KAWARAWM_TERMINAL`・`KAWARAWM_FILE_MANAGER`・`KAWARAWM_FONT`・`KAWARAWM_ANIMATIONS=0` は設定ファイルより優先します。

## ログとクラッシュ時の復旧

ログは `$XDG_STATE_HOME/kawarawm/kawarawm.log`（通常は `~/.local/state/kawarawm/kawarawm.log`）に書きます。大きくなると `kawarawm.log.old` に切り替えます。ネスト起動では端末に表示します。

KawaraWM が異常終了すると、起動スクリプトがすぐに起動し直します。River はその間も窓を保持しているので、アプリは閉じません。再起動した KawaraWM は、各窓のプロジェクト、ディスプレイ、並び順、浮かせた窓の位置を元に戻します。15 秒以内に 3 回続けて異常終了した場合はセッションを終了します。

## 開発

```sh
cargo test                  # 単体テスト
./scripts/smoke-test        # River を画面なしで起動し、窓の配置・通知・トレイ・再起動を確かめる
KAWARAWM_PREVIEW_DIR=/tmp/previews cargo test render_previews -- --ignored   # パネルやメニューを PNG に描く
```

`smoke-test` には River が必要です。`foot` があれば窓の配置とルール、`gdbus` があれば D-Bus のサービスも確かめます。`KAWARAWM_DEBUG=1` を付けて起動すると、窓の配置の変化をログに書きます。`KAWARAWM_PREVIEW_THEME=light` を付けるとライトテーマで描きます。

## 翻訳

表示言語は gettext と同じ規則で決めます。`LANGUAGE`（`ja:en` のようにコロン区切りで複数指定可）を優先し、なければ `LC_ALL`・`LC_MESSAGES`・`LANG` を見ます。`pt_BR` の翻訳がなければ `pt` を探し、どれもなければ英語で表示します。ロケールが `C` の場合は `LANGUAGE` を無視します。

翻訳は [po/](po/) にある gettext の PO ファイルで、ビルド時に KawaraWM に組み込みます。ソースでは英語の文を `tr("…")`、値を含む文を `tr!("{count} windows", count = n)` のように書きます。

新しい言語を追加する手順:

1. `scripts/update-translations --init de` で `po/de.po` を作る（`de` は言語コード。地域を分けるなら `pt_BR`）
2. `po/de.po` の各 `msgstr` に訳を書く。`{count}` などの名前はそのまま残し、語順は変えてよい。`#.` で始まる行は翻訳者向けの説明
3. [src/locale.rs](src/locale.rs) の `CATALOGS` に `("de", include_str!("../po/de.po"))` を足す
4. `cargo test` で、訳に誤った名前がないか確かめる

文言を変えたり足したりしたら `scripts/update-translations` を実行します。テンプレートの [po/kawarawm.pot](po/kawarawm.pot) と各言語の PO を更新し、訳の済んでいない文を空欄で追加します。日本語訳が欠けているとテストが失敗します。訳のない文は英語で表示します。複数形の区別には対応していません。また、文字の描画は左から右へ並べるだけなので、アラビア語などの右から左へ書く言語や、文字の合成が必要な文字体系は正しく表示できません。

## プロトコル

同梱XMLは River の [ウィンドウ管理プロトコル](https://codeberg.org/river/river/src/tag/v0.4.1/protocol/river-window-management-v1.xml) と [キーボードショートカットプロトコル](https://codeberg.org/river/river/src/tag/v0.4.1/protocol/river-xkb-bindings-v1.xml)（v0.4.1）、および v0.5.1 の [layer-shell 連携](https://codeberg.org/river/river/src/tag/v0.5.1/protocol/river-layer-shell-v1.xml)・[入力デバイス管理](https://codeberg.org/river/river/src/tag/v0.5.1/protocol/river-input-management-v1.xml)・[libinput 設定](https://codeberg.org/river/river/src/tag/v0.5.1/protocol/river-libinput-config-v1.xml)・[xkb 設定](https://codeberg.org/river/river/src/tag/v0.5.1/protocol/river-xkb-config-v1.xml) です。いずれも配布元の MIT ライセンス表記を保持しています。v0.5 のプロトコルは River が対応している場合だけ使い、River 0.4系では該当機能（キーボード・タッチパッドの設定、layer-shell の領域）を使わずに動きます。

## ライセンス

[MIT ライセンス](LICENSE)です。同梱の River のプロトコル XML は、それぞれのファイルにある MIT ライセンスに従います。
