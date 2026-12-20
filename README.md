# KawaraWM

[English](README.en.md) | 日本語

> **開発中（アルファ版）です。** 設定項目や動作は変わることがあります。作者が空いた時間に開発しているため、返事や修正には時間がかかることがあります。不具合や手順の誤りは [Issue](https://github.com/backspec3/kawara-wm/issues) で教えてください。

KawaraWM は River 0.4 系・0.5 系で動く、Rust 製のタイル型ウィンドウマネージャーです。各ディスプレイに壁紙とパネルを表示します。ゲームモードや Waydroid との連携も利用できます。

全ディスプレイで 1〜9 のうち同じプロジェクトを表示します。通常はプロジェクト 1 から始まり、ログイン時の復元を有効にすると前回の配置とプロジェクトに戻れます。窓はプロジェクトとディスプレイごとに自動で並び、配置は「格子」「メイン＋スタック」「1 枚ずつ表示」から選べます。

ダイアログは親ウィンドウと同じプロジェクト・ディスプレイで、親の上に重ねて表示します。プロジェクトを切り替えてもアプリは起動したままで、戻るとそのプロジェクトの窓とフォーカスが復元されます。

[起動](#起動) · [操作](#操作) · [ゲームモード](#ゲームモード) · [Android モード](#android-モード) · [プロジェクトセッション](#プロジェクトセッション) · [設定](#設定) · [開発](#開発)

## 起動

ビルドには安定版の Rust と Cargo を使います。起動には、ウィンドウ管理を別プロセスに委ねる River（パッケージ名は `river`）と D-Bus のセッション用コマンドが必要です。キーボードやポインティングデバイスの設定と layer-shell 連携を使う場合は River 0.5 系を選んでください。 [River の公式案内](https://isaacfreund.com/software/river/)

パネルとメニューの描画には Fontconfig とフォントを使います。アプリの起動やファイルを開く操作には `gio`、ディスプレイの変更には `wlr-randr` を使います。`wdisplays` は詳細なディスプレイ設定を別ウィンドウで開く場合に使います。端末は `foot` などのインストール済みのものから選びます。X11 アプリを使う場合は Xwayland が必要です。

既存の Wayland または X11 デスクトップ内で試す場合は、リポジトリのルートで次を実行します。スクリプトがリリースビルドと起動を行います。

```sh
./scripts/start-desktop --nested
```

Wayland 内で仮想出力を 2 つ作る場合は `WLR_WL_OUTPUTS=2 ./scripts/start-desktop --nested` を実行します。ホストがショートカットを処理する場合は、ネストした画面のパネルから操作できます。ネスト起動には専用のセッション D-Bus を使います。

River をホストにインストールした環境では、テキストコンソール（TTY）にログインして直接起動できます。

```sh
./scripts/start-desktop --native
```

### インストールとログイン画面からの起動

ユーザー用のインストールは管理者権限なしで行えます。

```sh
./scripts/install
~/.local/bin/kawarawm-session
```

ログイン画面から選べるようにするには、一般ユーザーでビルドしてから `/usr/local` にインストールします。

```sh
cargo build --release --locked
sudo ./scripts/install /usr/local
```

ログイン画面で **KawaraWM** を選ぶか、TTY で `kawarawm-session` を実行します。ログイン画面から起動する場合は、ログインシェルの `PATH` を取り込みます。

削除するときは、ユーザー用なら `./scripts/install --uninstall`、システム全体なら `sudo ./scripts/install --uninstall /usr/local` を実行します。

### Arch 系（Arch Linux・CachyOS・EndeavourOS など）

公式リポジトリの `river` を使います。インストール後に `river -version` でバージョンを確認できます。 [Arch Linux の River パッケージ](https://archlinux.org/packages/extra/x86_64/river/)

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

pacman で管理する場合は、[packaging/arch/PKGBUILD](packaging/arch/PKGBUILD) のあるディレクトリで一般ユーザーとしてビルドします。`kawarawm-git` は GitHub の既定ブランチからビルドして `/usr` に入り、ポータルと Xwayland も導入します。

```sh
cd packaging/arch
makepkg -si
```

更新するときは、そこでもう一度 `makepkg -si` を実行します。削除は `sudo pacman -R kawarawm-git` です。

### Ubuntu 系（Ubuntu・Linux Mint・Pop!_OS など）

`apt-cache policy river` でパッケージの候補を確認してください。対応版を取得できない環境では、River の手順に従って 0.5 系をソースから導入し、`river -version` で確認します。下の例では KawaraWM のビルドに rustup を使います。 [River のソースとビルド手順](https://codeberg.org/river/river) · [rustup](https://rustup.rs)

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

任意のツールは次のパッケージで入れます。

```sh
sudo apt install grim slurp xdg-desktop-portal-wlr xdg-desktop-portal-gtk policykit-1-gnome
```

画面ロックを使う場合は、Ubuntu 26.04 LTS 以降で `sudo apt install hyprlock` を実行してください。 [Ubuntu のパッケージ情報](https://packages.ubuntu.com/resolute/hyprlock)

更新するときは、`git pull` のあと `cargo build --release --locked` と `sudo ./scripts/install /usr/local` をもう一度実行します。

### Bazziteでネスト起動する場合

River がホストにない場合は、Bazzite の Wayland セッションから Distrobox を使えます。次は Fedora 44 のコンテナで、設定画面も使えるようにする例です。 [Fedora の River パッケージ](https://packages.fedoraproject.org/pkgs/river/river/)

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

この起動方法では Fcitx 5 の設定を `$XDG_CONFIG_HOME/kawarawm/ime/`（通常は `~/.config/kawarawm/ime/`）に保存します。対応するアプリでは Fcitx 5 の切り替えキー（通常は **Ctrl＋Space**）で Mozc を使えます。KawaraWM のアプリ検索欄はキーボードから直接文字を受け取ります。 [Fcitx の導入手順](https://fcitx-im.org/wiki/Setup_Fcitx_5/en)

### 一緒に使うツール

必要な機能に応じて、次のツールをインストールします。

| 機能 | ツール |
| --- | --- |
| 画面ロック | `hyprlock`（未インストールの場合は `waylock`、`gtklock` の順に検索） |
| ファイルの管理（Super＋E） | ファイルマネージャー（Nautilus・Dolphin・Thunar・Nemo・PCManFM-Qt など）。既定のアプリ（`mimeapps.list` の `inode/directory`）を使い、未設定ならインストール済みのものを探します |
| スクリーンショット | `grim`、範囲選択は `slurp` |
| アプリの画面共有・スクリーンショット | `xdg-desktop-portal-wlr` と `xdg-desktop-portal-gtk` |
| 管理者パスワードの確認 | `polkit-gnome` などの polkit エージェント（自動で起動） |
| Wi-Fi・Bluetooth・音量 | `nmcli`・`bluetoothctl`・`wpctl` |
| 明るさキー | 対応するバックライト。直接変更できない場合は `brightnessctl` を使います |

ログイン時には、必要に応じてインストール済みのパスワード保管サービス（oo7 または gnome-keyring）や polkit エージェントを起動します。通知やトレイは KawaraWM が提供します。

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
| Super＋Ctrl＋← / → | メイン＋スタックに切り替え、メインの窓の幅を狭く / 広くする |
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
| 浮かせた窓を Super＋左ドラッグ | 窓を動かす。別のディスプレイで離すと、そのディスプレイへ移す |
| タイル間のすき間を左ドラッグ | 格子とメイン＋スタックで、隣り合う列や、同じ列の上下の窓の比率を変える |
| Super＋Shift＋左ドラッグ | 格子やメイン＋スタックでは、ポインターに近いタイル境界を動かす。共有境界のないタイルは浮かせて大きさを変える。浮いている窓もリサイズできる |
| タイトルバーや窓の端をドラッグ | ダイアログと浮かせた窓を動かす・大きさを変える |
| Super＋Q、または窓の上で Super＋右クリック | アプリに通常の閉じる要求を送る |
| Super＋E | ファイルマネージャーでホームフォルダーを開く |
| Super＋L | 画面をロックする |
| Ctrl＋Alt＋Delete、またはパネル右端の電源ボタン | 電源メニューを開く。ハイバネートは利用可能な環境に表示する |
| 時計、または Super＋N | 通知センターを開く。通知の履歴、表示設定、ゲームモード、Android モードなどを操作する |
| 歯車、または Super＋, | KawaraWM 設定を開く |
| Super＋Shift＋N | 表示中の通知をすべて閉じる |
| Super＋V | クリップボードの履歴 |
| Print / Shift＋Print / Alt＋Print / Super＋Shift＋S | 対象のディスプレイ / 選択範囲 / フォーカス中の窓 / 選択範囲を撮影する |
| 音量キー・マイクミュートキー | 出力音量やミュート状態を変更し、結果を画面に表示する |
| 明るさキー | 画面の明るさを変えて画面に表示する |
| 再生・次・前・停止キー | 再生中のメディアプレーヤーを操作する |
| Super＋Alt＋N | 夜間モードを切り替える |
| パネルのゲームパッドのアイコン、または Super＋Alt＋G | ゲームモードを始める（確認あり）／終える |
| パネルの Android アイコン | 左クリックで専用プロジェクトと元のプロジェクトを切り替える。右クリックから **ウィンドウで開く** を選べる |
| Super＋Alt＋Space、またはパネルの配列表示 | キー配列を切り替える（2 つ以上設定した場合） |
| Super＋Alt＋R | 設定ファイルを再読み込みする |

`Super` は Windows ロゴキーです。キー割り当ては設定ファイルで変えられます。出力の接続を解除すると、その出力の窓は残っている出力に移ります。

Xwayland（X11）などでタイトルバーや窓の端から操作できない場合も、Super＋左ドラッグで移動し、Super＋Shift＋左ドラッグでリサイズできます。

アニメーションを有効にしていると、プロジェクトの切り替え時に窓が短くスライドします。番号を直接選ぶと、1〜9 の輪の上で近い方向に動きます。全画面表示の窓があるプロジェクトとの切り替えは即時です。

## パネル

- **窓の一覧**は、表示中のプロジェクトの窓をタイトルで示します。フォーカス中の窓には下線が付きます。
- **プロジェクト番号**には、窓があると枠が付き、別のプロジェクトのアプリから通知が届くと番号の下に印が付きます。
- **トレイ**は StatusNotifierItem に対応しています。アプリから受け取った画像やアイコンテーマの PNG・SVG を表示し、画像が見つからなければ頭文字を表示します。左クリックで開き、右クリックでメニュー、中クリックで副動作を行います。
- **バッテリー**には残量と充電状態が表示されます。クリックすると電源メニューを開きます。
- **時計**には未読通知や夜間モードの印が付きます。

## ゲームモード

パネルのゲームパッド、Super＋Alt＋G、または通知センターの **ゲームモード** から始めます。確認後、閉じる対象の窓だけをプロジェクトごとに保存し、保存できた窓に通常の終了を求めます。既定では Steam、Steam のゲーム、Gamescope、Heroic、Lutris の窓を開いたままにします。Android 連携を有効にしている場合は Waydroid も対象から外れます。

開始後はゲーム用のプロジェクト（既定は 9）を表示します。モード中に開いた窓は、個別ルールで指定した場合を除いて、アプリが決めた大きさで浮かせます。終了後に閉じた窓を開き直すには、プロジェクト番号を右クリックして **保存したプロジェクトを復元** を選びます。

`[game_mode]` の `steam_rules` は既定で有効です。Steam のゲーム（`steam_app_*`）をゲーム用プロジェクトに置いて切り替え、フレンドリストなど Steam の小さな窓を浮かせます。閉じずに残すアプリは `keep`、ゲーム用プロジェクトは `project`、ゲームを開くディスプレイは `output` と `app_ids` で設定します。専用 Android 表示を開いている場合は、先に Linux に戻ってからゲームモードを始めます。

## Android モード

**設定 → Android** を開き、検出状態に合わせて操作します。

| Waydroid の状態 | 操作 |
| --- | --- |
| 未導入 | **Waydroid をインストールして Android モードを追加** で、管理者認証を経て本体とイメージを導入します |
| 本体は導入済みでイメージの準備が必要 | **Android モードを追加** でイメージを準備します |
| セットアップ済み | **既存の Waydroid を使う** で連携を有効にします |

自動導入は CachyOS・Arch 系、通常版 Fedora、および設定済みの APT リポジトリから Waydroid を取得できる Debian・Ubuntu 系で使えます。Ubuntu 22.04・24.04・26.04 LTS は、パッケージが見つからないときに確認を経て署名付きの Waydroid リポジトリを追加できます。Fedora Atomic と Bazzite では先にホスト側で Waydroid を準備します。 [Waydroid の環境別導入手順](https://docs.waydro.id/usage/install-on-desktops) · [Bazzite のセットアップガイド](https://docs.bazzite.gg/Installing_and_Managing_Software/Waydroid_Setup_Guide/)

追加すると、パネルのゲームパッドの右隣に Android アイコンが表示されます。

- **左クリック**で、専用プロジェクト（既定は 8）に Android のホーム画面を最大化して表示します。もう一度左クリックすると、操作していたプロジェクトに戻ります。ウィンドウ表示で開いていた Android の窓も、専用表示に切り替える前にその窓があったプロジェクトに戻ります。
- **右クリック → ウィンドウで開く**で、Android のホーム画面を Linux アプリと同じプロジェクトに並べます。専用表示中に選ぶと、元のプロジェクトへ Android の窓を移します。**設定 → Android → ウィンドウで開く**からも同じ操作ができます。
- **別のプロジェクトへ移動**するには、パネルの Waydroid のウィンドウ項目を右クリックして移動先を選ぶか、Waydroid にフォーカスして **Super＋Alt＋Shift＋1〜9** を押します。専用表示から送ると、移動先のプロジェクトで通常のウィンドウとして表示されます。
- **別のモニターへ移動**するには、**Alt＋左ドラッグ**で Waydroid を掴み、移動先のモニターで離します。専用表示は続き、最大化・全画面は移動先の画面サイズに合わせます。最大化・全画面の窓を同じモニターで離すと、元の位置とサイズに戻ります。**Super＋Alt＋M** でも次のモニターへ送れます。浮いた窓の大きさは **Alt＋Shift＋左ドラッグ**で調整できます。

表示を切り替えても、Linux アプリと Android セッションは開いたままです。専用表示は通知センターからも切り替えられます。専用プロジェクトの番号は **設定 → Android** で変更できます。キーを割り当てるには `[bindings]` に `"Super+Alt+A" = "android-mode"` などを追加します。

自動導入では **Google Play ストアを含める** が既定で選ばれます。Linux のロケールを取得できる場合は **Linux と同じ表示言語を使う** も選ばれます。あとから **Android の言語設定を開く** で変更できます。アプリは Play ストア、または Android 起動中に **APK をインストール…** から追加できます。

既存の標準イメージを切り替える場合は、Android を停止し、**Google Play 付きイメージに切り替え…** から Waydroid を開いて **Android with Google Apps** を選びます。イメージの入れ替え前には、必要な Android データをバックアップしてください。Play Protect の認証手順は設定画面から開けます。 [Waydroid の Play Protect 認証手順](https://docs.waydro.id/faq/google-play-certification)

初回起動後は、Android の IPv4 アドレス取得、DNS 名前解決、外部 HTTPS を確認します。起動中は **Android の接続を確認** から再確認できます。Linux 側の接続が正常で、UFW または firewalld が有効な環境では、Android 側に接続トラブルがあると **Waydroid の通信を許可…** が表示されます。内容を確認して適用すると、Waydroid 用のルールを保存して再確認します。 [Waydroid のネットワーク設定](https://docs.waydro.id/debugging/networking-issues)

セッションを終了するには **Android を停止** を選びます。**KawaraWM 連携を無効化** はパネルや通知センターの Android 操作を隠し、Waydroid のアプリやデータを保持します。別のデスクトップで Waydroid が動いている場合は、設定に接続先の状態が表示されます。

Bazzite ＋ Distrobox では、ホストからネストした River の Wayland ソケットに接続できることが必要です。接続診断とファイアウォール設定は、対応する Linux ホスト上のセッションで利用できます。 [Android モードの設計](docs/android-mode.md)

## 通知

KawaraWM は通知サーバー（`org.freedesktop.Notifications`）として動き、通知を右上に最大 4 件表示します。既定の動作がある通知はクリックで実行でき、× で閉じられます。緊急の通知には自動で消えるまでの時間を設定しません。

通知センターから最大 50 件の履歴を確認・消去できます。**通知を表示しない** をオンにすると、新しい通常の通知は履歴に回ります。緊急通知や音量などの操作結果は引き続き表示されます。

夜間モードは通知センターまたは Super＋Alt＋N で切り替えられます。自動切り替えは `[night_light]` の `enabled`、`start`、`end` で設定し、`temperature` で色温度を指定します。利用には River のガンマ制御が必要です。

## 画面ロックと電源

既定のロック画面は hyprlock で表示します。KawaraWM が壁紙をぼかして暗くし、hyprlock 用の設定を生成します。自分の hyprlock 設定を使う場合は `[commands]` に `lock = "hyprlock"` を指定します。既定のロック画面に切り替えるには `lock` の行を削除します。 [hyprlock の設定リファレンス](https://wiki.hypr.land/hypr-ecosystem/user/hyprlock/)

- 標準では操作が途切れてから 5 分でロックし、10 分でディスプレイを消します。`[idle]` で秒数を変更でき、`0` で個別に無効化できます。表示中の全画面ウィンドウや `org.freedesktop.ScreenSaver` の抑止がある間はタイマーを止めます。
- 標準では logind を使ってサスペンド前にロックします。`loginctl lock-session` でもロックできます。
- 電源メニューのログアウト・再起動・シャットダウンには確認が入ります。ログアウトは River のセッション終了機能を使い、サスペンドなどの電源操作には logind が必要です。

## クリップボード履歴

コピーしたテキストをメモリーに最大 50 件保持します。Super＋V で履歴を開き、選んだ項目をコピーし直すか、**履歴を消去** で消せます。パスワードマネージャーが秘密としてマークしたテキストは履歴から除外します。River が `ext-data-control-v1` を提供する環境で利用できます。

## スクリーンショット

Print はポインターがあるディスプレイを撮影します。ポインターから選べないときは、フォーカス中の窓のディスプレイや既定のディスプレイを使います。Shift＋Print または Super＋Shift＋S で範囲を選び、Alt＋Print でフォーカス中の窓の範囲を撮影します。

画像は `XDG_PICTURES_DIR` の `Screenshots` フォルダー（通常は `~/Pictures/Screenshots`）に PNG で保存します。保存先は `[commands]` の `screenshot_dir` で変更できます。クリップボード連携が使えるときは画像もコピーします。保存通知をクリックすると画像を開けます。

## ウェブアプリ（PWA）

Chrome・Chromium 系ブラウザーでウェブアプリをインストールし、ブラウザーがアプリ一覧に登録すると、KawaraWM のランチャー（**Super＋Space**）にアプリ名とアイコンが表示されます。PWA の行には、ブラウザーのプロファイルと、開いているプロジェクトが表示されます。

- **Enter または左クリック**で、表示中のプロジェクトにある同じ PWA を手前に出します。そこに窓がなければ、登録したブラウザーに起動を依頼します。
- **Shift＋Enter または右クリック**で、別のプロジェクトにある同じ PWA を手前に出します。複数のプロジェクトに開いているときは、最後に手前に出した窓に移ります。
- **プロジェクトの保存と復元**では、登録済みのウェブアプリとブラウザープロファイルを識別します。足りない窓は同じ登録から起動します。

Flatpak 版も、ブラウザーがデスクトップへの登録を完了すると一覧に表示されます。ランチャーはユーザー用とシステム用の Flatpak エクスポート先も検索します。ブラウザー側のデスクトップ登録については Flextop を参照してください。 [Flextop の仕様](https://github.com/refi64/flextop#readme)

窓の再利用と配置の復元には、ブラウザーで PWA を独立したウィンドウとして開く設定が必要です。旧式のウィンドウ識別子からは、同じ PWA の登録が一つの場合にプロファイルを特定できます。

## プロジェクトセッション

プロジェクト番号を右クリックし、**配置を保存** でアプリ、タイル順、モニター、最大化・全画面の状態、最後のフォーカスを保存します。**保存してウィンドウを閉じる** は保存に成功してから、アプリに通常のウィンドウ終了を要求します。作業中の文書の確認は各アプリに任せます。

ドラッグで調整したタイルの比率は、プロジェクト・モニター・配置方式・タイル数ごとに保持します。**配置を保存**すると、次回のプロジェクト復元にも比率が引き継がれます。

**保存したプロジェクトを復元** で、開いている同じアプリの窓を再利用し、足りない窓のアプリを起動します。KawaraWM を再起動したあとも、同じ操作で復元できます。保存時のモニターが外れている場合は、接続中のモニターにタイル配置します。

保存先は `$XDG_STATE_HOME/kawarawm/project-N.json` です。未設定の場合は `~/.local/state/kawarawm/` を使います。保存するのはアプリの識別情報と配置です。開いていたファイルやタブの復元は各アプリが行います。識別や起動ができなかった窓は、復元結果に未復元として表示されます。

### 自動保存とログイン時の復元

すべてのプロジェクトの配置は、窓を開く・閉じる・動かすなどの変化があると、その 30 秒後に自動で保存します。その間の変化はまとめて保存し、変化がない間は何もしません。パネルの電源メニューからログアウト・再起動・シャットダウンを選んだときは、その時点の配置を保存します。保存先は `$XDG_STATE_HOME/kawarawm/autosave.json` で、**配置を保存** で保存したプロジェクトとは別のファイルです。

**設定 → セッション → ログイン時に前回の窓を開き直す**、または `[session]` の `restore_on_login = true` で有効にします。既定ではオフです。窓のあったプロジェクトを順に復元し、最後に前回表示していたプロジェクトに切り替えます。連携中の Waydroid の窓は自動保存から外れます。異常終了後に、River が保持している窓の配置を戻す機能は [ログとクラッシュ時の復旧](#ログとクラッシュ時の復旧) を参照してください。

## クイック設定

- **Wi-Fi** は NetworkManager の `nmcli` でオン・オフ、ネットワークの再検索と接続を行います。新しい暗号化ネットワークでは端末にパスワード入力を表示します。詳細設定には `nm-connection-editor` を使います。
- **Bluetooth** は BlueZ の `bluetoothctl` でオン・オフと、ペアリング済み機器の接続・切断を行います。新規ペアリングは Blueman の `blueman-manager` で行います。
- **音量** は WirePlumber の `wpctl` で、既定の出力先の切り替え、音量調整とミュートができます。スライダーは左右キーでも調整できます。入力デバイスは **設定 → サウンド**、アプリごとの音量は `pavucontrol` で調整します。

設定アプリは個別にインストールできます。Distrobox から起動する場合は、使うコマンドをコンテナ内にもインストールし、ホストのシステム D-Bus や PipeWire にアクセスできる状態で起動してください。

## 設定

パネルの歯車または **Super＋,** で **KawaraWM 設定**を開きます。デスクトップを右クリックして **壁紙を変更…** を選ぶと、壁紙ページを直接開けます。設定画面には Python 3、PyGObject、GTK 4 が必要です。ディスプレイのプレビューは PyGObject の Cairo バインディングを使います。 [Ubuntu の Cairo バインディング](https://packages.ubuntu.com/noble/python3-gi-cairo)

- **壁紙**では PNG・JPEG や内蔵の壁紙、表示方法を選べます。デスクトップ上でプレビューし、**適用**で保存します。ダーク・ライトの配色は選んだ時点で反映・保存されます。
- **ディスプレイ**は通知センターの **ディスプレイ設定…** からも開けます。プレビュー上で画面を並べ、解像度、リフレッシュレート、倍率、回転、位置、オン・オフを変更できます。**適用**で `[[output]]` に保存し、`wlr-randr` で反映します。画面構成を変更した場合は 15 秒以内に **維持する** を押してください。**詳細なディスプレイ設定…** は `[commands]` の `display_settings`（既定は `wdisplays`）を開きます。
  - **プライマリーディスプレイ** は新しい窓の既定の配置先です。**自動**の場合は、通常ポインターのあるディスプレイを使います。**ゲームの起動先** はゲームモードにかかわらず `[game_mode]` の `app_ids`（既定は `steam_app_*` と `gamescope*`）に一致する窓に適用します。ゲームの起動先が使えない場合は通常の配置に戻ります。個別の `[[rule]]` の `output` が優先されます。
- **フォント**ではパネルとランチャーの書体を選び、日本語の表示もプレビューできます。
- **サウンド**では入出力先、音量、ミュートを即時変更できます。詳細設定は `pavucontrol` で開きます。
- **キーボード**では配列、バリアント、オプション、Num Lock、リピートを編集できます。入力デバイスの設定には対応する River 0.5 系が必要です。タッチパッドとマウスの設定は TOML で編集します。
- **セッション**ではログイン時のウィンドウ復元を切り替えます。
- **Android** では Waydroid の導入・連携、専用プロジェクトの変更、起動と停止を行います。
- **ショートカット**は Super＋F1 で直接開けます。有効なキーと動作を検索し、編集して **適用** で保存できます。River 0.4 系でも使えます。

設定ファイルは `$XDG_CONFIG_HOME/kawarawm/config.toml`（通常は `~/.config/kawarawm/config.toml`）です。通知センターの **設定ファイルを編集…** を選ぶと、説明付きの見本を作って開きます。見本は [data/config.toml](data/config.toml) にもあります。保存すると自動で読み込み直します。Super＋Alt＋R でも再読み込みできます。書き方に誤りがあると通知で知らせます。保存時の自動の読み込みでは、直すまで今の設定のまま動きます。Super＋Alt＋R やログイン時に誤りがあると、既定値で動きます。

設定ファイルの主な項目です。

| セクション | 内容 |
| --- | --- |
| `autostart` | ログイン時に起動するコマンドの一覧。`~/.config/autostart` などの XDG 自動起動にも対応します |
| `[general]` | 端末、ファイルマネージャー、アニメーション、既定の配置、窓の間隔、メインの幅、12 時間表示、既定のキー割り当て、XDG 自動起動 |
| `[appearance]` | 配色（`theme = "dark"` または `"light"`）、フォント、壁紙（PNG・JPEG）と表示方法、枠の太さと色、カーソルテーマ |
| `[keyboard]` | キー配列（`"jp,us"` のように複数可）、バリアント、モデル、オプション、キーリピート、Num Lock。配列関連の項目を省略すると、`XKB_DEFAULT_*` やシステムのキーマップを参照します |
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

`KAWARAWM_CONFIG` で設定ファイルの場所を変更できます。`KAWARAWM_TERMINAL`・`KAWARAWM_FILE_MANAGER`・`KAWARAWM_FONT` は対応する設定より優先し、`KAWARAWM_ANIMATIONS=0` でアニメーションを無効にします。

## ログとクラッシュ時の復旧

ログは `$XDG_STATE_HOME/kawarawm/kawarawm.log`（通常は `~/.local/state/kawarawm/kawarawm.log`）に書きます。サイズの上限に達すると直前のログを `kawarawm.log.old` に移します。`KAWARAWM_LOG` に別のパスや `stderr` を指定できます。ネスト起動の既定は `stderr` です。

KawaraWM が異常終了すると、起動スクリプトが再起動します。River が保持している窓は、記録されていたプロジェクト、ディスプレイ、タイル順、浮かせた窓の位置とサイズなどを復元します。起動から 15 秒未満での異常終了が 3 回続くと、スクリプトはセッションを終了します。

## 開発

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
./scripts/smoke-test        # River を画面なしで起動し、窓の配置・通知・トレイ・再起動を確かめる
KAWARAWM_PREVIEW_DIR=/tmp/previews cargo test render_previews -- --ignored   # パネルやメニューを PNG に描く
```

`smoke-test` には River と `dbus-run-session` が必要です。`foot` があれば窓の配置とルール、`gdbus` があれば D-Bus のサービスも確かめます。CI では設定画面の Python 構文と翻訳テンプレートも確認します。`KAWARAWM_DEBUG=1` で配置変更をログに書き、`KAWARAWM_PREVIEW_THEME=light` でライトテーマのプレビューを生成できます。 [CI の設定](.github/workflows/ci.yml)

## 翻訳

表示言語は gettext と同じ規則で決めます。`LANGUAGE`（`ja:en` のようにコロン区切りで複数指定可）を優先し、なければ `LC_ALL`・`LC_MESSAGES`・`LANG` を見ます。`pt_BR` の翻訳がなければ `pt` を探し、どれもなければ英語で表示します。ロケールが `C` の場合は `LANGUAGE` を無視します。

翻訳は [po/](po/) にある gettext の PO ファイルで、ビルド時に KawaraWM に組み込みます。ソースでは英語の文を `tr("…")`、値を含む文を `tr!("{count} windows", count = n)` のように書きます。

新しい言語は次の手順で追加します。

1. `scripts/update-translations --init de` で `po/de.po` を作る（`de` は言語コード。地域を分けるなら `pt_BR`）
2. `po/de.po` の各 `msgstr` に訳を書く。`{count}` などの名前はそのまま残し、語順は変えてよい。`#.` で始まる行は翻訳者向けの説明
3. [src/locale.rs](src/locale.rs) の `CATALOGS` に `("de", include_str!("../po/de.po"))` を足す
4. `cargo test` で、訳に誤った名前がないか確かめる

文言を変えたり足したりしたら `scripts/update-translations` を実行します。テンプレートの [po/kawarawm.pot](po/kawarawm.pot) と各言語の PO を更新し、訳の済んでいない文を空欄で追加します。日本語訳が欠けているとテストが失敗します。訳のない文は英語で表示します。複数形の区別には対応していません。また、文字の描画は左から右へ並べるだけなので、アラビア語などの右から左へ書く言語や、文字の合成が必要な文字体系は正しく表示できません。

## プロトコル

起動には River の `river-window-management-v1` と `river-xkb-bindings-v1` が必要です。River 0.5 の layer-shell 連携と入力デバイス設定は、対応プロトコルを利用できる場合に有効になります。同梱の XML は配布元の MIT ライセンス表記を保持しています。 [同梱のプロトコル XML](protocol/) · [River の仕様](https://isaacfreund.com/software/river/)

## ライセンス

[MIT ライセンス](LICENSE)です。同梱の River のプロトコル XML は、それぞれのファイルにある MIT ライセンスに従います。
