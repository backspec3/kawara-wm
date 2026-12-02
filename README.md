# KawaraWM

KawaraWM は River 0.4系で動く Rust 製のタイル型ウィンドウマネージャーです。起動すると各ディスプレイに壁紙とパネルが表示されます。パネルの **Apps** からインストール済みのアプリを検索し、端末ボタンから端末を開けます。

ディスプレイはすべて同じプロジェクトを表示します。起動時はプロジェクト1です。通常の窓はプロジェクト・ディスプレイごとに開いた順に自動配置されます。1枚ならパネル下の領域全体、2枚なら左右、3枚以上なら列と行に分けて並びます。窓を開閉したり、別のプロジェクトやディスプレイへ送ったりすると、自動で並び直します。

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

どちらの場合もパネル右端の **×** から終了を選べます。アプリを終了する前に作業を保存してください。ネスト起動に使った端末の Ctrl+C でも終了できます。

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

## 操作

| 操作 | 動作 |
| --- | --- |
| **Apps** または Super＋Space | アプリ一覧を開く。アプリ名を入力して絞り込み、クリックまたは Enter で起動する |
| **>_** または Super＋Enter | 端末を開く |
| **Windows** または Super＋Alt＋Tab | 現在のプロジェクトの窓を順に切り替える |
| パネル右側の Wi-Fi・Bluetooth・音量アイコン | クイック設定を開く。上下キーと Enter でも項目を操作できる |
| パネルの **1〜9** または Super＋Alt＋1〜9 | 全ディスプレイのプロジェクトを切り替える |
| プロジェクト番号の上で下スクロール、または Super＋Alt＋↓ | 次のプロジェクトへ進む。9 の次は 1 |
| プロジェクト番号の上で上スクロール、または Super＋Alt＋↑ | 前のプロジェクトへ戻る。1 の前は 9 |
| プロジェクト番号を右クリック | 保存、復元、保存して閉じる操作を開く |
| Super＋Alt＋S / O / X | 表示中のプロジェクトを保存 / 復元 / 保存して閉じる |
| Super＋Alt＋Shift＋1〜9 | フォーカス中の窓と関連ダイアログを別のプロジェクトに送る |
| Super＋Alt＋M | フォーカス中の窓と関連ダイアログを次のディスプレイに送る |
| Super＋F | パネルの下まで最大化する。再度押すとタイル配置や元の大きさに戻る |
| Super＋F11 | 全画面表示を切り替える |
| タイトルバーをドラッグ、または Super＋左ドラッグ | ダイアログを移動する |
| 窓の端をドラッグ、または Super＋Shift＋左ドラッグ | ダイアログの大きさを変える |
| Super＋Q、または窓の上で Super＋右クリック | アプリに通常の閉じる要求を送る |

`Super` は Windows ロゴキーです。出力の接続を解除すると、その出力の窓は残っている出力に移ります。プロジェクトの窓と配置はセッション中に保持します。

プロジェクトを切り替えると、窓が短くスライドしながら手前と奥を入れ替えます。番号を直接選ぶと、1〜9 の輪の上で近い方向に動きます。全画面表示の窓があるプロジェクトとの切り替えは即時です。すべての切り替えを即時にするには `KAWARAWM_ANIMATIONS=0 ./scripts/start-desktop --nested` で起動します。

## プロジェクトセッション

プロジェクト番号を右クリックし、**Save layout** でアプリ、タイル順、モニター、最大化・全画面の状態、最後のフォーカスを保存します。**Save and close windows** は保存に成功してから、アプリに通常のウィンドウ終了を要求します。作業中の文書の確認は各アプリに任せます。

**Restore saved project** で、開いている同じアプリの窓を再利用し、足りない窓のアプリを起動します。KawaraWM を再起動したあとも、同じ操作で復元できます。保存時のモニターが外れている場合は、接続中のモニターにタイル配置します。

保存先は `$XDG_STATE_HOME/kawarawm/project-N.json` です。未設定の場合は `~/.local/state/kawarawm/` を使います。ウィンドウの識別情報や起動方法がないアプリ、複数ウィンドウの起動要求に応えないアプリは、復元結果に未復元として表示されます。ファイル、ブラウザーのタブ、端末内のコマンドは各アプリの復元機能に依存します。

## クイック設定

- **Wi-Fi** は NetworkManager の `nmcli` でオン・オフ、ネットワークの再検索と接続を行います。新しい暗号化ネットワークでは端末にパスワード入力を表示します。詳細設定には `nm-connection-editor` を使います。
- **Bluetooth** は BlueZ の `bluetoothctl` でオン・オフと、ペアリング済み機器の接続・切断を行います。新規ペアリングは Blueman の `blueman-manager` で行います。
- **音量** は WirePlumber の `wpctl` で、音量スライダー、ミュート、既定の出力先の切り替えを操作できます。スライダーは左右キーでも調整できます。アプリごとの音量は `pavucontrol` で調整します。

設定アプリは個別にインストールできます。Distrobox から起動する場合は、使うコマンドをコンテナ内にもインストールし、ホストのシステム D-Bus や PipeWire にアクセスできる状態で起動してください。

## 設定

`KAWARAWM_TERMINAL` で端末の実行ファイル、`KAWARAWM_FONT` でパネルとランチャーのフォントファイルを指定できます。アプリ一覧は XDG の `applications` ディレクトリにある `.desktop` ファイルから作成し、表示条件に該当するアプリを `gio launch` で開きます。

```sh
KAWARAWM_TERMINAL=foot ./scripts/start-desktop --nested
```

## プロトコル

同梱XMLは River v0.4.1 の [ウィンドウ管理プロトコル](https://github.com/riverwm/river/blob/v0.4.1/protocol/river-window-management-v1.xml) と [キーボードショートカットプロトコル](https://github.com/riverwm/river/blob/v0.4.1/protocol/river-xkb-bindings-v1.xml) です。いずれも配布元のMITライセンス表記を保持しています。
