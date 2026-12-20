# Android モードの設計

KawaraWM の設定から、希望するユーザーだけが Android 実行環境を追加できるようにする。実行環境には Waydroid を使い、パネルと通知センターから Android のホーム画面と普段の Linux 作業を行き来できるようにする。Android は既存の River セッション内のプロジェクトで表示する。 [Waydroid の導入手順](https://docs.waydro.id/usage/install-on-desktops)

## 初回導入と日常の操作

1. **設定 → Android** に検出結果を表示する。対象環境では **Waydroid をインストールして Android モードを追加** を押すと Waydroid 本体とイメージの導入が始まる。管理者認証が必要な処理ではシステムの認証ダイアログを開く。準備済みの Waydroid があれば **既存の Waydroid を使う** で有効化できる。
2. 設定画面には **Waydroid をインストール中**、**Android イメージを準備中** など、実際の工程を表示する。完了時にパネルのゲームパッドの右隣に Android アイコンを追加し、通知センターにも切り替え項目を表示する。
3. パネルの Android アイコン、通知センターの **Android モード**、または任意で割り当てた `android-mode` ショートカットから起動する。Android のホーム画面を既定でプロジェクト 8 に最大化し、表示できたらそのプロジェクトに切り替える。プロジェクト番号は設定で変更できる。
4. 同じ操作で **Linux に戻る**。開始前のプロジェクトへ戻り、Linux のアプリとウィンドウ配置を保持する。Android セッションは再切り替えに備えて稼働を続ける。Android 側の処理も続くため、終了したいときは設定の **Android を停止** を使う。
5. 設定で **KawaraWM 連携を無効化** すると操作項目を非表示にする。Waydroid のパッケージ、アプリ、データは保持する。

パネルの Android アイコンを右クリックするか、**設定 → Android** から **ウィンドウで開く** を選ぶと、同じ Android ホーム画面を現在のプロジェクトのレイアウトに加える。専用表示から選んだ場合は、表示開始前のプロジェクトに移す。ウィンドウ表示から専用表示に切り替えたあと、アイコンをもう一度左クリックすると Android の窓も元のプロジェクトに戻る。

初回導入時は Google Play ストア付きの `GAPPS` と Play ストアなしの `VANILLA` を選べる。準備済みの標準 `VANILLA` を検出した場合は、Android を停止した状態で Waydroid 公式のセットアップ画面を開ける。イメージの入れ替えはユーザーがその画面で開始する。Play Protect の認証手順は設定画面から開ける。**APK をインストール…** はローカルファイルを実行中のセッションに `waydroid app install` で渡す。 [Waydroid の CLI](https://docs.waydro.id/usage/waydroid-command-line-options)、[Android アプリのインストール手順](https://docs.waydro.id/usage/install-and-run-android-applications)、[Play Protect 認証手順](https://docs.waydro.id/faq/google-play-certification)

## 初回設定

**設定 → Android** では **Google Play ストアを含める** と、Linux の言語を取得できる場合は **Linux と同じ表示言語を使う** を既定で選ぶ。インストール操作から、パッケージ導入、イメージ準備、バックグラウンドでの初回起動、接続確認まで進む。既存の Waydroid を使う場合は、連携を有効にする。

- **表示言語**。イメージの初期化時に Linux のロケールを Android の言語タグに変換し、Waydroid の初回起動用プロパティに設定する。日本語は `ja-JP`。Android 自身が保存した言語は次回起動時に優先される。**Android の言語設定を開く** から既存環境でも変更できる。 [Android の言語設定を開く API](https://developer.android.com/reference/android/provider/Settings#ACTION_LOCALE_SETTINGS)・[Android の起動時のロケール取得](https://android.googlesource.com/platform/frameworks/base/+/556f2734cce34e64a2b3a377284f3434aa12747d/core/jni/AndroidRuntime.cpp)
- **ネットワーク**。Android コンテナの IPv4 アドレスを確認し、Android から接続テスト先への DNS 名前解決と HTTPS 応答を確認する。失敗時は同じ接続先を Linux から確認する。診断に必要なコンテナ内のコマンドは管理者認証を通して実行する。認証を取り消した場合も、導入済みの Android を開いて再確認できる。 [Waydroid のネットワーク設定](https://docs.waydro.id/debugging/networking-issues)
- **UFW**。了承後に `waydroid0` 上で DHCP と DNS を許可し、Waydroid の IPv4 サブネットから検出した上流インターフェースへの転送を許可する。上流インターフェースが変わった場合は接続を再確認する。 [UFW のルール構文](https://man.archlinux.org/man/ufw.8.en)
- **firewalld**。了承後に `waydroid0` 専用のゾーンに DHCP と DNS のサービスを追加し、IPv4 の外向き転送ポリシーを作る。すでに別のゾーンに割り当てられている場合は、その割り当てを尊重する。設定反映時の再読み込みで、実行時のみの設定は破棄される。 [firewalld のポリシー](https://firewalld.org/documentation/man-pages/firewalld.policies)
- **導入結果**。イメージ準備とネットワーク確認の結果を表示し、接続診断が失敗した場合も Android を開く操作と再確認を残す。Google Play の認証を求められた場合は設定画面の公式手順を案内する。 [Play Protect 認証手順](https://docs.waydro.id/faq/google-play-certification)

検証は、日本語の Linux セッションで新規導入と後からの言語変更を試し、Android の再起動後も設定が保持されることを確かめる。ネットワークは、通常の接続、UFW が有効で転送を拒否する環境、ホスト自体がオフラインの環境で試す。UFW の承認を取り消した場合は診断結果を表示し、承認した場合は Android から DNS と HTTPS が通ることを確認する。

## ホストごとの導入

| 環境 | 導入方法 |
| --- | --- |
| CachyOS・Arch 系 | 設定済みのパッケージデータベースから `pacman` で Waydroid を導入し、Android イメージを準備する。カーネルの Binder 対応が必要。 [CachyOS のパッケージ情報](https://dashboard.cachyos.org/package/extra/any/waydroid)、[ArchWiki](https://wiki.archlinux.org/title/Waydroid) |
| 通常版 Fedora | 公式リポジトリの Waydroid を導入し、Android イメージを準備する。 [Fedora のパッケージ情報](https://packages.fedoraproject.org/pkgs/waydroid/waydroid/) |
| Ubuntu 22.04・24.04・26.04 LTS | APT に候補がなければ、確認後に既存の索引を更新する。それでも候補がなければ Waydroid 公式リポジトリを追加する。公開鍵はそのリポジトリの `Signed-By` に限定し、既存のソースがある場合はその設定を利用する。 [Waydroid の導入手順](https://docs.waydro.id/usage/install-on-desktops) |
| Ubuntu 26.10 以降・Debian 系 | 設定済みの APT リポジトリから Waydroid を取得できる場合は自動導入する。 [Waydroid の導入手順](https://docs.waydro.id/usage/install-on-desktops) |
| Fedora Atomic | ホスト側の `rpm-ostree` で導入・初期化した Waydroid を利用する。 [Waydroid の導入手順](https://docs.waydro.id/usage/install-on-desktops) |
| Bazzite | ホストの Waydroid を利用する。初版の導入画面から、Bazzite 公式の `ujust configure-waydroid` による初期化を案内する。Bazzite 側の GPU 固有の設定もこの経路に任せる。 [Bazzite の設定ガイド](https://docs.bazzite.gg/Installing_and_Managing_Software/Waydroid_Setup_Guide/) |
| Bazzite ＋ Distrobox 上の River | ホスト側の Waydroid を呼び出し、Android の画面がネストした River の Wayland ソケットに接続できるかを先に検証する。ホストから状態を取得できた段階では、セットアップ済みの表示にとどめる。Android ウィンドウを River が検出できた環境でモード切り替えを提供する。 [KawaraWM の開発環境](../README.md#bazziteでネスト起動する場合)、[Distrobox のホストコマンド実行](https://github.com/89luca89/distrobox/blob/main/docs/posts/execute_commands_on_host.md) |

管理者権限はパッケージ導入、イメージ初期化、サービス起動、接続診断と承認済みのネットワーク設定に使う。polkit を通してシステム側のコマンドを実行し、昇格処理へ渡す配布版コード名とロケールは検証済みの値に限る。Android セッション、画面、APK 操作はログインユーザーで実行する。 [polkit の pkexec マニュアル](https://freedesktop.org/software/polkit/docs/latest/pkexec.1.html)・[Waydroid の導入手順](https://docs.waydro.id/usage/install-on-desktops)

## 状態と切り替え

- **導入状態**は「未導入」「初期設定が必要」「準備中」「利用可能」「要対応」を持つ。Waydroid の実状態から判定し、認証の取り消しや失敗後も再検出する。再試行は完了済みの工程を飛ばし、初期化済みの環境には強制初期化を行わない。設定画面を閉じても、実行中の導入と結果通知を継続する。
- **表示状態**は「Linux」「起動中」「Android」を持つ。`waydroid show-full-ui` の終了コードと、River が対象ウィンドウを表示できることは別に確認する。表示先のプロジェクトと出力を決めてから切り替える。タイムアウト時は元の画面で原因を通知する。ホーム画面を閉じたときは表示状態を Linux に戻す。起動待ちの間にユーザーが別プロジェクトへ移動した場合、その移動を尊重して準備完了だけを通知する。
- モードの切り替えは既存の `switch_project` とウィンドウ配置を再利用する。ゲームモードとの同時有効化は避け、もう一方を開始する操作には現在のモードを終了する案内を出す。ゲームモードの保存・終了処理はゲームモードに限定する。 [ゲームモードの現行仕様](../README.md#ゲームモード)
- Android の表示状態はログイン時の復元対象から外す。Waydroid の稼働状態は起動・切り替え時に確認し、別のデスクトップで動いている場合は接続先を案内する。切り替え操作から既存セッションを終了したり、別の Wayland ソケットに移したりしない。

## 実装箇所と検証順

1. **導入済み環境で表示経路を確認。** 通常版 Fedora と、README の Bazzite ＋ Distrobox で、Waydroid のウィンドウを River が報告する `app_id` と表示タイミングを採取する。Bazzite では既存ランチャーによる実行先も確認する。ウィンドウを特定できたら切り替えと復帰を組み込む。
2. **設定と状態通知を接続。** [src/config.rs](../src/config.rs) に `[android_mode]` の `enabled`（既定 `false`）と `project`（既定 `8`）を追加する。`enabled` はユーザーの連携設定を表し、導入済みかどうかは検出結果で管理する。[src/desktop.rs](../src/desktop.rs) の通知センターと、[src/settings.rs](../src/settings.rs)・[data/settings.py](../data/settings.py) の設定画面を接続する。
3. **初回導入と APK 操作を追加。** Waydroid の照会・導入・起動は `src/android.rs` のバックグラウンド処理に置き、[src/events.rs](../src/events.rs) で進捗と結果を [src/main.rs](../src/main.rs) に届ける。導入や起動の連打は進行中の処理にまとめる。通常版 Fedora で初回導入から APK 起動まで通す。

完了条件は、未導入の対応環境でボタン一つから導入が始まること、導入済みの環境はデータを維持して利用できること、起動と終了の操作を繰り返しても Linux のウィンドウが元の配置で残ること。認証取り消し、ダウンロード失敗、ウィンドウ未表示、導入中の設定画面の再表示、ゲームモードとの切り替えを確認する。Bazzite ＋ Distrobox はホスト側と River 側それぞれの結果を記録する。

## 実装の検証状況

ヘッドレスの River で、CachyOS の模擬導入からパネルへのアイコン追加、実際のパネル操作による切り替えと復帰を確認した。認証取り消し・ダウンロード失敗からの再試行、同一プロジェクトからの復帰、セッション再利用、APK パスの引き渡し、停止と無効化も確認した。GTK 設定画面と APK ファイル選択画面の起動も確認した。実パッケージの導入、実際の APK 起動、Bazzite ＋ Distrobox の表示は実機確認が残っている。

Ubuntu・Fedora を模した隔離環境で、パッケージ導入、Google Play 付きイメージの初期化、日本語設定の書き込み、Linux とのウィンドウ併用を確認した。Linux 側が接続できない場合の診断、UFW と firewalld のルール適用後の再確認、GTK 設定画面の確認とキャンセルも検証した。Ubuntu 24.04 Base の APT でも、生成した設定でリポジトリの署名検証と Waydroid のパッケージ候補取得を確認した。Ubuntu・Fedora 実機での初回起動、日本語の表示、通信、音声、アプリの動作は確認が残っている。
