# KawaraWM

KawaraWM は River 0.4系・0.5系で動く Rust 製のタイル型ウィンドウマネージャーです。起動すると各ディスプレイに壁紙とパネルが表示されます。パネルには、アプリ一覧、端末、プロジェクト番号、開いている窓の一覧、トレイ、クイック設定、バッテリー、時計、電源ボタンが並びます。

ディスプレイはすべて同じプロジェクトを表示します。起動時はプロジェクト1です。通常の窓はプロジェクト・ディスプレイごとに開いた順に自動配置されます。配置は「格子」「メイン＋スタック」「1 枚ずつ表示」から選べます。窓を開閉したり、別のプロジェクトやディスプレイへ送ったりすると、自動で並び直します。

ダイアログは親ウィンドウと同じプロジェクト・ディスプレイで、親の上に重ねて表示します。プロジェクトを切り替えてもアプリは起動したままで、戻るとそのプロジェクトの窓とフォーカスが復元されます。

## 起動

ビルドには Rust と Cargo が必要です。実行には River、D-Bus のセッション用コマンド、Fontconfig とフォント、アプリ起動用の `gio` を使います。端末は `foot` など、インストール済みのものを自動で選びます。X11 アプリも使う場合は Xwayland をインストールします。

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

`/usr/local` にインストールする場合は、先に自分のユーザーで `cargo build --release --locked` を実行してください。インストール後は TTY から `kawarawm-session` でも起動できます。

### Bazziteでネスト起動する場合

River がホストにない場合は、Bazzite の Wayland セッションから Distrobox を使えます。次は Fedora 44 のコンテナでの例です。

```sh
distrobox create --name river-dev --image registry.fedoraproject.org/fedora:44
distrobox enter river-dev
sudo dnf install cargo rustfmt river foot fontconfig google-noto-sans-vf-fonts glib2 dbus-daemon dbus-tools
river -version
./scripts/start-desktop --nested
```

### 日本語表示と入力

日本語ロケールではパネルやメニューを日本語で表示し、翻訳があるアプリ名も日本語になります。日本語の文字を描画するには Noto Sans JP などの日本語フォントをインストールしてください。

Fedora コンテナで Mozc による日本語入力を使う場合は、次のパッケージをインストールします。

```sh
sudo dnf install glibc-langpack-ja google-noto-sans-jp-fonts fcitx5 fcitx5-mozc fcitx5-gtk3 fcitx5-gtk4 fcitx5-qt6 ptyxis
```

```sh
LC_ALL=ja_JP.UTF-8 KAWARAWM_IME=fcitx5 ./scripts/start-desktop --nested
```

Fcitx 5 の設定は `$XDG_CONFIG_HOME/kawarawm/ime/` に保存します。`XDG_CONFIG_HOME` が未設定の場合は `~/.config` を使います。**Ctrl＋Space** で Mozc を有効にすると、対応するアプリや Ptyxis の端末で日本語を入力できます。KawaraWM のアプリ検索欄はキーボードから直接文字を受け取ります。

### 一緒に使うツール

次のツールは必要な機能を使うときだけインストールしてください。ないときは、その操作で案内を表示します。

| 機能 | ツール |
| --- | --- |
| 画面ロック | `swaylock`（`waylock`・`gtklock` も可） |
| スクリーンショット | `grim`、範囲選択は `slurp` |
| ディスプレイの解像度・倍率・配置 | `wlr-randr`（設定ファイルの `[[output]]`）、GUI は `wdisplays` |
| アプリの画面共有・スクリーンショット | `xdg-desktop-portal-wlr` と `xdg-desktop-portal-gtk` |
| 管理者パスワードの確認 | `polkit-gnome` などの polkit エージェント（自動で起動） |
| Wi-Fi・Bluetooth・音量 | `nmcli`・`bluetoothctl`・`wpctl` |

通知、トレイ、クリップボード履歴、夜間モード、無操作時のロックと画面オフ、キーボードとタッチパッドの設定は KawaraWM が自分で行います。ログイン時には、パスワードを保管するサービス（oo7 または gnome-keyring）と polkit エージェントも起動します。

## 操作

| 操作 | 動作 |
| --- | --- |
| **アプリ** または Super＋Space | アプリ一覧を開く。よく使うアプリ・最近使ったアプリが上に並ぶ。アプリ名を入力して絞り込み、クリックまたは Enter で起動する |
| **>_** または Super＋Enter | 端末を開く |
| パネルの窓の名前 | その窓にフォーカスする。中クリックで閉じる |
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
| Super＋Shift＋左ドラッグ | 窓の大きさを変える。タイル配置の窓は浮かせてから変える |
| タイトルバーや窓の端をドラッグ | ダイアログと浮かせた窓を動かす・大きさを変える |
| Super＋Q、または窓の上で Super＋右クリック | アプリに通常の閉じる要求を送る |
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
| Super＋Alt＋Space、またはパネルの配列表示 | キー配列を切り替える（2 つ以上設定した場合） |
| Super＋Alt＋R | 設定ファイルを再読み込みする |

`Super` は Windows ロゴキーです。キー割り当ては設定ファイルで変えられます。出力の接続を解除すると、その出力の窓は残っている出力に移ります。

プロジェクトを切り替えると、窓が短くスライドしながら手前と奥を入れ替えます。番号を直接選ぶと、1〜9 の輪の上で近い方向に動きます。全画面表示の窓があるプロジェクトとの切り替えは即時です。

## パネル

- **窓の一覧**: 表示中のプロジェクトの窓をタイトルで並べます。フォーカス中の窓は下線で示します。
- **プロジェクト番号**: 窓があるプロジェクトは枠付きで表示します。別のプロジェクトのアプリから通知が届くと、番号の下に印が付きます。
- **トレイ**: StatusNotifierItem に対応したアプリ（`nm-applet --indicator`、Steam、Discord など）のアイコンを表示します。左クリックで開き、右クリックでメニュー、中クリックで副動作を行います。PNG のアイコンだけを表示し、SVG だけのアイコンは頭文字で表示します。
- **バッテリー**: ノート PC では残量と充電中を表示します。クリックで電源メニューを開きます。
- **時計**: 未読の通知があると点が付き、夜間モード中は橙色の点が付きます。

## ゲームモード

パネルのゲームパッドのアイコン、Super＋Alt＋G、または通知センターの **ゲームモード** から始めます。確認のあと、Steam・ゲームの窓・ゲームランチャー（Heroic、Lutris）以外の窓があるプロジェクトをすべて保存し、そのアプリに通常の終了を求めます。未保存の文書の確認は各アプリに任せます。そのあとゲーム用のプロジェクト（既定は 9）を表示します。

ゲームモードを終えても、閉じたプロジェクトは閉じたままです。必要なときにプロジェクト番号を右クリックし、**保存したプロジェクトを復元** で開き直します。

Steam のゲームの窓（`steam_app_*`）は、ゲームモードでなくてもゲーム用のプロジェクトに置かれ、そのプロジェクトに切り替わります。フレンドリストや設定など Steam の小さな窓は浮かせて開きます。閉じない窓やゲーム用のプロジェクトは設定ファイルの `[game_mode]` で変えられます。

## 通知

KawaraWM は通知サーバー（`org.freedesktop.Notifications`）として動き、通知を画面右上に表示します。クリックするとアプリの既定の動作を行い、× で閉じます。ボタン付きの通知はボタンも表示します。緊急の通知は自動では消えません。

通知センターで「通知を表示しない」をオンにすると、緊急以外の通知は履歴にだけ残ります。

## 画面ロックと電源

- 一定時間操作がないと画面をロックし、さらに時間がたつと画面を消します。全画面表示の窓がある間と、アプリが `org.freedesktop.ScreenSaver` で抑止している間は行いません。
- サスペンドの前に画面をロックします（logind を使います）。`loginctl lock-session` でもロックできます。
- 電源メニューのログアウト・再起動・シャットダウンは確認してから実行します。

## クリップボード履歴

コピーしたテキストを最大 50 件記録します。Super＋V で一覧を開き、選ぶと再びコピーされます。パスワードマネージャーが秘密として渡したテキストは記録しません。履歴はメモリーにだけあり、ログアウトすると消えます。

スクリーンショットは `~/Pictures/Screenshots`（`XDG_PICTURES_DIR` に従います）に保存し、画像をクリップボードにもコピーします。通知をクリックすると画像を開きます。

## プロジェクトセッション

プロジェクト番号を右クリックし、**配置を保存** でアプリ、タイル順、モニター、最大化・全画面の状態、最後のフォーカスを保存します。**保存してウィンドウを閉じる** は保存に成功してから、アプリに通常のウィンドウ終了を要求します。作業中の文書の確認は各アプリに任せます。

**保存したプロジェクトを復元** で、開いている同じアプリの窓を再利用し、足りない窓のアプリを起動します。KawaraWM を再起動したあとも、同じ操作で復元できます。保存時のモニターが外れている場合は、接続中のモニターにタイル配置します。

保存先は `$XDG_STATE_HOME/kawarawm/project-N.json` です。未設定の場合は `~/.local/state/kawarawm/` を使います。ウィンドウの識別情報や起動方法がないアプリ、複数ウィンドウの起動要求に応えないアプリは、復元結果に未復元として表示されます。ファイル、ブラウザーのタブ、端末内のコマンドは各アプリの復元機能に依存します。

## クイック設定

- **Wi-Fi** は NetworkManager の `nmcli` でオン・オフ、ネットワークの再検索と接続を行います。新しい暗号化ネットワークでは端末にパスワード入力を表示します。詳細設定には `nm-connection-editor` を使います。
- **Bluetooth** は BlueZ の `bluetoothctl` でオン・オフと、ペアリング済み機器の接続・切断を行います。新規ペアリングは Blueman の `blueman-manager` で行います。
- **音量** は WirePlumber の `wpctl` で、音量スライダー、ミュート、既定の出力先の切り替えを操作できます。スライダーは左右キーでも調整できます。アプリごとの音量は `pavucontrol` で調整します。

設定アプリは個別にインストールできます。Distrobox から起動する場合は、使うコマンドをコンテナ内にもインストールし、ホストのシステム D-Bus や PipeWire にアクセスできる状態で起動してください。

## 設定

設定ファイルは `$XDG_CONFIG_HOME/kawarawm/config.toml`（通常は `~/.config/kawarawm/config.toml`）です。通知センターの **設定ファイルを編集…** を選ぶと、説明付きの見本を作って開きます。見本は [data/config.toml](data/config.toml) にもあります。保存したら Super＋Alt＋R で再読み込みします。書き方に誤りがあると、既定値で動きながら通知で知らせます。

主な項目:

| セクション | 内容 |
| --- | --- |
| `autostart` | ログイン時に起動するコマンドの一覧。`~/.config/autostart` などの XDG 自動起動にも対応します |
| `[general]` | 端末、アニメーション、既定の配置、窓の間隔、メインの幅、12 時間表示 |
| `[appearance]` | フォント、壁紙（PNG・JPEG）と表示方法、枠の太さと色、カーソルテーマ |
| `[keyboard]` | キー配列（`"jp,us"` のように複数可）、オプション、キーリピート、NumLock。配列を書かなければ、システムの配列（`localectl` で設定したもの）を使います |
| `[touchpad]`・`[mouse]` | タップ、ナチュラルスクロール、入力中の無効化、加速、クリック方法、スクロール速度 |
| `[idle]` | ロックまでと画面オフまでの秒数、サスペンド前のロック |
| `[night_light]` | 夜間モードの時間帯と色温度 |
| `[game_mode]` | ゲーム用のプロジェクト、ゲームモードで閉じない窓、Steam のルール |
| `[commands]` | ロック、polkit エージェント、ディスプレイ設定、スクリーンショットの保存先、バックライト |
| `[bindings]` | キー割り当て。`"Super+E" = "spawn nautilus"` のように書き、`"none"` で無効にします |
| `[[rule]]` | 窓ごとのルール。`app_id`・`title`（`*` が使えます）で選び、プロジェクト、ディスプレイ、浮かせる、最大化、全画面、大きさを指定します |
| `[[output]]` | ディスプレイの解像度・倍率・位置・回転。`wlr-randr` で適用します |

環境変数 `KAWARAWM_TERMINAL`・`KAWARAWM_FONT`・`KAWARAWM_ANIMATIONS=0` は設定ファイルより優先します。

## ログとクラッシュ時の復旧

ログは `$XDG_STATE_HOME/kawarawm/kawarawm.log`（通常は `~/.local/state/kawarawm/kawarawm.log`）に書きます。大きくなると `kawarawm.log.old` に切り替えます。ネスト起動では端末に表示します。

KawaraWM が異常終了すると、起動スクリプトがすぐに起動し直します。River はその間も窓を保持しているので、アプリは閉じません。再起動した KawaraWM は、各窓のプロジェクト、ディスプレイ、並び順、浮かせた窓の位置を元に戻します。15 秒以内に 3 回続けて異常終了した場合はセッションを終了します。

## 開発

```sh
cargo test                  # 単体テスト
./scripts/smoke-test        # River を画面なしで起動し、窓の配置・通知・トレイ・再起動を確かめる
KAWARAWM_PREVIEW_DIR=/tmp/previews cargo test render_previews -- --ignored   # パネルやメニューを PNG に描く
```

`smoke-test` には River が必要です。`foot` があれば窓の配置とルール、`gdbus` があれば D-Bus のサービスも確かめます。`KAWARAWM_DEBUG=1` を付けて起動すると、窓の配置の変化をログに書きます。

## プロトコル

同梱XMLは River の [ウィンドウ管理プロトコル](https://codeberg.org/river/river/src/tag/v0.4.1/protocol/river-window-management-v1.xml) と [キーボードショートカットプロトコル](https://codeberg.org/river/river/src/tag/v0.4.1/protocol/river-xkb-bindings-v1.xml)（v0.4.1）、および v0.5.1 の [layer-shell 連携](https://codeberg.org/river/river/src/tag/v0.5.1/protocol/river-layer-shell-v1.xml)・[入力デバイス管理](https://codeberg.org/river/river/src/tag/v0.5.1/protocol/river-input-management-v1.xml)・[libinput 設定](https://codeberg.org/river/river/src/tag/v0.5.1/protocol/river-libinput-config-v1.xml)・[xkb 設定](https://codeberg.org/river/river/src/tag/v0.5.1/protocol/river-xkb-config-v1.xml) です。いずれも配布元の MIT ライセンス表記を保持しています。v0.5 のプロトコルは River が対応している場合だけ使い、River 0.4系では該当機能（キーボード・タッチパッドの設定、layer-shell の領域）を使わずに動きます。
