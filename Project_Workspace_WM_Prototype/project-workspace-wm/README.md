# Project Workspace WM

River 0.4系で動くRust製のデスクトップです。起動すると各ディスプレイに壁紙とパネルが表示されます。パネルの **Apps** からインストール済みのアプリを検索し、端末ボタンから端末を開けます。

ディスプレイはすべて同じプロジェクトを表示します。起動時はプロジェクト1です。新しい窓は表示中のプロジェクトに入り、ダイアログは親ウィンドウのプロジェクトに入ります。プロジェクトを切り替えてもアプリは起動したままで、戻ると窓の位置とフォーカスが復元されます。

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

## 操作

| 操作 | 動作 |
| --- | --- |
| **Apps** または Super＋Space | アプリ一覧を開く。アプリ名を入力して絞り込み、クリックまたは Enter で起動する |
| **>_** または Super＋Enter | 端末を開く |
| **Windows** または Super＋Alt＋Tab | 現在のプロジェクトの窓を順に切り替える |
| パネルの **1〜9** または Super＋Alt＋1〜9 | 全ディスプレイのプロジェクトを切り替える |
| Super＋Alt＋Shift＋1〜9 | フォーカス中の窓と関連ダイアログを別のプロジェクトに送る |
| Super＋Alt＋M | フォーカス中の窓と関連ダイアログを次のディスプレイに送る |
| Super＋F | パネルの下まで最大化する。再度押すと元の大きさに戻る |
| Super＋F11 | 全画面表示を切り替える |
| タイトルバーをドラッグ、または Super＋左ドラッグ | 窓を移動する |
| 窓の端をドラッグ、または Super＋Shift＋左ドラッグ | 窓の大きさを変える |
| Super＋Q、または窓の上で Super＋右クリック | アプリに通常の閉じる要求を送る |

`Super` は Windows ロゴキーです。出力の接続を解除すると、その出力の窓は残っている出力に移ります。プロジェクトの窓と配置はセッション中に保持します。

## 設定

`NEXTWM_TERMINAL` で端末の実行ファイル、`NEXTWM_FONT` でパネルとランチャーのフォントファイルを指定できます。アプリ一覧は XDG の `applications` ディレクトリにある `.desktop` ファイルから作成し、表示条件に該当するアプリを `gio launch` で開きます。

```sh
NEXTWM_TERMINAL=foot ./scripts/start-desktop --nested
```

## プロトコル

同梱XMLは River v0.4.1 の [ウィンドウ管理プロトコル](https://github.com/riverwm/river/blob/v0.4.1/protocol/river-window-management-v1.xml) と [キーボードショートカットプロトコル](https://github.com/riverwm/river/blob/v0.4.1/protocol/river-xkb-bindings-v1.xml) です。いずれも配布元のMITライセンス表記を保持しています。
