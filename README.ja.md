<p align="center">
  <img src="docs/assets/banner.svg" alt="Ferrox: Rust で作った小さくて安全なサーバー OS" width="100%">
</p>

<p align="center">
  <a href="README.md">English</a> ·
  <a href="README.ko.md">한국어</a> ·
  <b>日本語</b> ·
  <a href="README.zh-CN.md">简体中文</a> ·
  <a href="README.es.md">Español</a>
</p>

<p align="center">
  <img alt="Rust で記述" src="https://img.shields.io/badge/written%20in-Rust-b7410e?logo=rust&logoColor=white">
  <img alt="x86_64" src="https://img.shields.io/badge/arch-x86__64-555">
  <img alt="UEFI と BIOS で起動" src="https://img.shields.io/badge/boot-UEFI%20%7C%20BIOS%20%7C%20PVH-2f6fb0">
  <img alt="自動テスト 882 件" src="https://img.shields.io/badge/tests-882%20automated-2ea44f">
  <a href="LICENSE"><img alt="MIT ライセンス" src="https://img.shields.io/badge/license-MIT-blue"></a>
  <img alt="状態: 実験的" src="https://img.shields.io/badge/status-experimental-orange">
</p>

**Ferrox** は Rust でゼロから書いた x86_64 オペレーティングシステムです。1 行の文字を表示するだけのブートローダーから始まり、段階を重ねて、今ではマルチコアのカーネルが Linux のプログラムを改変なしで動かし、Web ページを配信し、落ちたサービスを再起動し、署名されたパッケージだけをインストールします。段階 20 からは、起動すると Linux のようにログイン画面が迎えます。本物の GNU bash、`sudo` と `su`、`nano`、`man` があり、BusyBox の約 400 のコマンド (`ls -al`、`vi`、`top`、`grep`、`tar`、`ping` など) もそのまま使えます。段階 21 からは、手元のコンピューターから `ssh` でログインし、`scp` と `sftp` でファイルを転送し、HTTPS で Web ページを配信できます。`curl` は OpenSSL で証明書を検証します。段階 22 からは、Firecracker のように仮想マシンマネージャーがファームウェアやブートローダーなしでカーネルを直接起動でき (PVH)、カーネルが自分の起動時間を測って表示します。段階 23 からは、Firecracker のような microVM の少ないデバイスでも動きます。virtio-mmio のネットワーク、ログインできるシリアルコンソール、カーネルコマンドラインから受け取る IP アドレス・時刻・デバイスです。段階 24 からは、Firecracker が提供する唯一のディスクである virtio-blk にも `/disk` を置けます。段階 25 からは、Cloud Hypervisor のように古い PC のタイマーチップ (PIT) と割り込みコントローラー (PIC) がないマシンでも起動します。I/O APIC とローカル APIC タイマーで動き、縮小ハードウェア ACPI で電源を切ります。段階 26 からは動的リンクしたプログラムも動きます。カーネルが musl のローダー `/lib/ld-musl-x86_64.so.1` を一緒に読み込み、ローダーが `/lib` の共有ライブラリをつなぎます (`dlopen` も使えます)。段階 27 からは、エージェントが bash の次によく呼ぶ git 2.43 と Python 3.12 (sqlite3、ctypes、asyncio、multiprocessing) も動きます。その下には本物の共有メモリ (`mmap` の `MAP_SHARED`) があります。段階 28 からは `ls`、`cp`、`sort`、`date`、`df` など約 90 のコマンドが GNU coreutils 9.7 になり、オプションが Linux と同じです。イベントループを使うプログラムのための `eventfd` もあります。段階 29 からは時計がホストに合わせて動きます。カーネルのコマンドラインに `ferrox.ntp=` を渡すと、起動時に NTP で 1 秒よりずっと小さな差まで合わせ、その後は `ntpd` が保ちます。KVM ではカーネルが kvmclock からホストの時刻を読みます。段階 30 からは、VM の中の誰も止められないカーネルの監査記録が残ります。起動したプログラム、変更したファイル、ネットワーク接続を、誰が行い結果がどうだったかとともに 1 行ずつ JSON で書き、`/proc/audit` で読めるほか、2 つ目のシリアルポートからその場で VM の外へ送ります。段階 31 からは curl 以外でも TLS が使えます。Python に OpenSSL 3.5 の `ssl` が入り、git が https で clone し、`pip` が https のパッケージ一覧から純 Python パッケージを入れ、`openssl` コマンドで鍵と証明書を作れます。段階 32 からはルートファイルシステムをディスクイメージで起動でき、エージェントが `/` に入れたものや変えたものが再起動後も残ります。root は tmpfs、bind マウント、読み取り専用の再マウント、ほかのディスク（Linux と同じ `vda`、`vdb`、…）を `mount`・`umount` できます。段階 33 からは、メモリより多くを求めるプログラムがあっても落ちません。Linux と同じくカーネルが最もメモリを使っているプロセスを終わらせて記録し（`oom_score_adj` で順番を変えられます）、アドレス空間・開いたファイル・ファイルサイズ・CPU 時間・プロセス数の `ulimit` 制限を守ります。段階 34 からは、イベントループやファイル監視、複数プロセスのプログラムが期待する Linux のシステムコールもあります。`timerfd`、`signalfd`、`inotify`、`memfd_create`、`waitid`、`preadv`・`pwritev`、`copy_file_range`、`close_range`、System V の共有メモリ・セマフォ・メッセージキュー（`ipcs`・`ipcrm` も動きます）です。段階 35 からは IPv6 も使えます。eth0 はリンクローカルアドレスと、ルーター広告からのグローバルアドレス（SLAAC）を持ち、近隣探索で相手を見つけます。`ping6` が動き、TCP と UDP が `AF_INET6` ソケットで動きます。`::` に bind したソケットは `IPV6_V6ONLY` でなければ IPv4 の相手も受け付けます（`ip -6 addr` や `/proc/net/tcp6` で見えます）。段階 36 からは `/sys` と `/dev/rtc0` もあります。CPU・ネットワークカード・ディスク・時計チップを Linux と同じく `/sys` から読め（`/sys/class/net/eth0/address`、`/sys/devices/system/cpu/online`）、`hwclock` で時計チップを読み書きします。段階 37 からは画面にハングルや漢字、かなも表示されます。コンソールが UTF-8 を読んで GNU Unifont で描き、全角文字は musl の `wcwidth` と同じ数え方で 2 桁を使うので、bash のカーソルがずれません（`cat /usr/share/ferrox/hello-unicode.txt`）。段階 38 からは、作業をポリシーファイルの中に閉じ込められます。読み書きできるパス、実行できるプログラム、接続できるホストとポートを決めるとカーネルが守り、root でも外せません（`*.github.com` のような名前は、その作業が受け取った DNS の答えからアドレスを学びます）。`sandbox -f agent -- bash` でそのようなエージェントのセッションを開き、その中では `sudo` でも root になれず、拒否はすべて監査ログに残ります。Web サーバーはそれぞれ自分のポリシーの中で `www-data` として動きます。段階 39 からはイメージが 2 種類あります。コア版は BusyBox、Ferrox のツール、musl ローダーだけを収め、ルートファイルシステムは 2.53 MB、カーネルと合わせて圧縮すると 2.12 MB で、Tiny Core の Core ISO (19.5 MiB) の約 9 分の 1 です。フル版はこれまでのものをすべて収め、圧縮して 18.37 MB で CorePure64 (24.7 MiB) より小さくなります。コア版では大きなプログラム (Python と pip、git、curl、OpenSSL、bash、nano、Lua、pigz) を `pkg install python` のように署名付きパッケージで入れます。段階 40 からはカーネルのヒープが 4 MiB から始まって必要なときだけ増え、RAM ディスクのファイルはコピーせずブートローダーが置いた場所から読みます。そのためコア版はメモリ 48 MB、フル版は 128 MB で起動し、最初のプログラムを起動するときの使用メモリは約 5.5 MB です（以前は 193.7 MiB）。段階 41 からは起動時に syslogd・klogd・crond が動き、ログは /var/log/messages に残り、`crontab -e` が使えます。フル版には IANA のタイムゾーンデータがあるので `TZ=Asia/Seoul date` や Python の `zoneinfo` が動き、カーネルコマンドラインの `ferrox.tz=` でタイムゾーンを決められます。段階 42 からは配布ファイルがあります。カーネルが xz で圧縮した initrd を自分で展開し、カーネル内のフォントはハングルとラテン文字だけにして（フル版は完全なフォントを initrd から読みます）、release カーネルは 1.50 MB です。microVM 用のコア版はカーネルと initrd の 2 ファイルで合わせて 2.57 MB、BIOS と UEFI で起動するコア版 ISO は 3.61 MB です（`python3 tools/mkdist.py`）。カーネル全体は約 3 万行で、一人で読み切れる大きさです。

```text
$ git clone https://github.com/bgm5768/ferrox && cd ferrox
$ cargo run          # OS をビルドして QEMU で 4 CPU 起動
```

<p align="center">
  <img src="screenshots/21-stage20-sudo.png" alt="Ferrox: user でログインし、bash で sudo id、sudo tty、su -" width="88%">
  <br>
  <sub>起動するとすぐに root のシェルです。<code>ls -al</code>、<code>uname -a</code>、<code>history</code> が Linux と同じように動きます。BusyBox は改変なしで Ferrox 自身のカーネルの上で動いています。</sub>
</p>

## Ferrox の特長

| | |
|---|---|
| 🦀 **メモリ安全なカーネル** | カーネルまで Rust で書いているので、バッファオーバーフローや解放済みメモリの使用といった C カーネルによくあるバグを言語が防ぎます。`unsafe` はハードウェアに直接触れる部分だけです。 |
| 🛡️ **最初から堅牢** | W^X を強制し、書き込みと実行を同時に許すメモリは拒否します (Linux は既定で許可します)。さらにスタック・ヒープ・mmap の ASLR、NX、SMEP、UMIP も有効です。 |
| 🧱 **作業ごとの囲い** | 段階 38 から、ポリシーファイルがプロセスのまとまりに読み書き・実行・接続を許す範囲を決め、カーネルが守ります。シンボリックリンクやハードリンク、`argv[0]` のすり替え、setuid、動的ローダー、JIT メモリでは回り込めず、外すこともできません。サービスは `www-data` として自分のポリシーの中で動きます。 |
| 🐧 **Linux のプログラムをそのまま** | Linux x86_64 のシステムコールを約 180 個サポート。musl で静的リンクまたは動的リンクしたプログラムは改変なしで動きます: 約 400 個のコマンドを持つ BusyBox が標準のユーザーランドで、ほかに Lua 5.4、4 スレッドで動く pigz (出力は Linux と同一)。本物の tty (termios、ジョブ制御)、ファイルの所有者と権限、シンボリックリンク、`/proc`、`/dev` があるので、`vi`、`top`、`ps` などもそのまま使えます。 |
| 🔏 **署名付きパッケージ** | パッケージマネージャー `pkg` は、システムが信頼する Ed25519 鍵で署名されたリポジトリだけを受け付けます。各パッケージは SHA-256 で確認し、古いインデックスへの巻き戻しを防ぎ、鍵の交換もできます。 |
| 💾 **ファイルが残る** | `/disk` は本物のディスク上のファイルシステムです。書いたファイルは再起動後もそのまま残り、バックアップ対象のリストを管理する必要はありません。 |
| 🔁 **落ちても戻るサービス** | サービスマネージャー `svd` が起動時にサーバーを立ち上げ、落ちたら 1、2、4 … 30 秒の間隔で再起動し、ログを `/var/log` に残します。操作は `svc` で行います。 |
| ⚡ **マルチコア向け設計** | CPU ごとの実行キューとワークスティーリング、TCP 接続ごとのロック、CPU ごとに受信キューと MSI-X 割り込みを割り当てる virtio-net。組み込みのロック順序チェッカーは負荷の下でも違反 0 件です。 |
| ↩️ **直前のコマンドを取り消せる** | コマンドごとのファイル変更をカーネルが記録します。`undo` で消したフォルダーや上書きしたファイルが戻り、`undo redo` でやり直せます（段階 50）。再起動や停電の後でも使えます（段階 55）。 |
| 🔑 **秘密鍵は VM の外に** | VM にあるのは代わりのトークンだけです。本物の API キーは手元の PC のプロキシが、許可したリクエストにだけ入れます（段階 52）。 |
| ✅ **段階ごとに自動テスト** | 882 件の自動テストが OS を実際に起動し、シェルのコマンドやキー入力からパッケージ、ネットワーク、スレッドまで確認します。BIOS・UEFI・PVH、4 CPU と 1 CPU、QEMU microvm のすべてで実行します。 |

## ひと目で

| | |
|---|---|
| カーネル | Rust で約 3 万行 |
| 2 つのエディション | コア版: ルートファイルシステム 2.58 MB、ダウンロード（カーネル + xz の initrd）3.28 MB、ISO 4.33 MB。フル版: 42.80 MB、xz の initrd 17.51 MB、ISO 20.88 MB ([Tiny Core との比較](docs/stages/stage-39.md)、[段階 53](docs/stages/stage-53.md)) |
| メモリ | 256 MB で動作 |
| 同梱プログラム | bash、sudo、nano、man (mandoc)、OpenSSL、git、Python 3.12 と pip、GNU coreutils、BusyBox (約 400 コマンド)、Rust 製ツール 25 個、C プログラム 30 個、Lua、pigz |
| ネットワーク | 自作の TCP/IP スタック、virtio-net (マルチキュー) と e1000 ドライバー |
| Web サーバー | 4 CPU で毎秒約 9,200 リクエスト (KVM なしの QEMU、tap ネットワーク、同時接続 32) |

## すぐに試す

必要なのは **Rust** ([rustup](https://rustup.rs) でインストール) と **QEMU** だけです。nightly のバージョンは `rust-toolchain.toml` で固定されていて、最初のビルド時に自動でインストールされます。

<details open>
<summary><b>Windows</b></summary>

1. [rustup.rs](https://rustup.rs) の `rustup-init.exe` で Rust を、[Git for Windows](https://git-scm.com/download/win) で git をインストールします。
2. [qemu.org/download](https://www.qemu.org/download/#windows) からリンクされている Windows 用インストーラーで QEMU をインストールします。UEFI ファームウェアも一緒に入ります。
3. `C:\Program Files\qemu` を `PATH` に追加するか、QEMU の場所を指定します。
   ```bat
   set QEMU=C:\Program Files\qemu\qemu-system-x86_64.exe
   ```
4. ターミナルで:
   ```bat
   git clone https://github.com/bgm5768/ferrox
   cd ferrox
   cargo run
   ```

Windows でのネイティブビルドは新しく追加したもので、まだ実機の Windows PC では試していません。問題があれば [Issue](https://github.com/bgm5768/ferrox/issues) で教えてください。
</details>

<details>
<summary><b>macOS</b></summary>

```sh
brew install qemu          # UEFI ファームウェアも含まれます
git clone https://github.com/bgm5768/ferrox && cd ferrox
cargo run
```
Apple シリコンでも動きます。QEMU が x86_64 をエミュレートするので少し遅くなります。
</details>

<details>
<summary><b>Linux</b></summary>

```sh
sudo apt install qemu-system-x86 ovmf        # Ubuntu、Debian
sudo dnf install qemu-system-x86 edk2-ovmf   # Fedora
sudo pacman -S qemu-full edk2-ovmf           # Arch
git clone https://github.com/bgm5768/ferrox && cd ferrox
cargo run
```
</details>

ほかの起動方法:

```sh
cargo run -- bios            # 従来の BIOS で起動 (UEFI ファームウェア不要)
MYOS_SMP=1 cargo run         # 4 CPU ではなく 1 CPU で起動
cargo run -- images          # ディスクイメージのパスを表示 (USB に書き込むとき)
MYOS_PROFILE=core cargo run  # 小さなコア版で起動 (Windows: set MYOS_PROFILE=core)
python3 tools/size_report.py # 各エディションの中身と大きさ
```

コア版では大きなプログラムを署名付きパッケージで受け取ります。署名鍵を一度作ってビルドし、パッケージを配信します。

```sh
python3 tools/pkgtool.py keygen me     # 次のビルドで keys/me.pub がイメージに入ります
cargo build
python3 tools/pkgtool.py ports         # Python, git, curl, OpenSSL, bash, nano, Lua, pigz -> repo-ports/
python3 tools/pkgtool.py serve repo-ports
MYOS_PROFILE=core cargo run           # 別のターミナルで。中で: pkg update; pkg install python git
```

### まずはこれを試してみてください

```text
ferrox login: root        パスワード ferrox (または user / user)
sudo id                   user で: コマンドを 1 つ root で実行
nano notes.txt            Ctrl+O で保存、Ctrl+X で終了
man bash                  マニュアル、q で終了 (man ferrox も)
ls -al /etc               いつもの Linux コマンド (BusyBox)
vi hello.txt              i で入力、Esc、:wq で保存
top                       プロセス一覧、q で終了
history                   上矢印、Tab、Ctrl+Z、jobs、fg も使えます
ping -c 3 10.0.2.2        Ferrox の TCP/IP でホストへ
svc                       起動時に立ち上がったサービス (web, www, ssh, https)
lua /home/hello.lua       改変なしの Lua 5.4
cthread                   Linux スレッドのテスト 25 件
echo hi > /disk/note.txt  再起動しても残ります
lockstat                  Ferrox のロックと CPU の統計
poweroff                  電源を切る
```

起動中に、手元のコンピューターで <http://127.0.0.1:5581/> (epoll Web サーバー) と <http://127.0.0.1:5582/> (BusyBox httpd) を開いてみてください。端末から `ssh -p 5522 user@127.0.0.1` (パスワード `user`) でログインすることもできます。Windows 10 と 11 に付属の OpenSSH クライアントでも動きます。<https://127.0.0.1:5543/> は同じページを自己署名証明書の HTTPS で配信します。

<details>
<summary><b>署名付きパッケージマネージャーを試す</b></summary>

自分の署名鍵を一度作り、イメージがその鍵を信頼するよう再ビルドしてから、サンプルリポジトリを配信します (Windows では `python3` の代わりに `py`)。

```sh
python3 tools/pkgtool.py keygen mykey     # 秘密鍵はプロジェクトフォルダーの外に作られます
cargo build                               # keys/mykey.pub をイメージに組み込みます
python3 tools/pkgtool.py all              # サンプルパッケージを作り、インデックスを付けて署名します
python3 tools/pkgtool.py serve repo       # 127.0.0.1:8080 で配信します
```

別のターミナルで `cargo run` を実行し、Ferrox の中で:

```text
pkg update                signature ok: signed by mykey
pkg install motd          motd と依存パッケージをインストール
motd
```
</details>

## ギャラリー

<table>
  <tr>
    <td><img src="screenshots/12-stage11-linux-c-programs.png" alt="改変なしで動く C プログラムと Lua"></td>
    <td><img src="screenshots/10-stage10-signatures.png" alt="署名のないリポジトリや偽造されたリポジトリを拒否"></td>
  </tr>
  <tr>
    <td align="center"><sub>Linux 向けにビルドした C プログラムと Lua がそのまま動きます</sub></td>
    <td align="center"><sub>署名のない、または偽造されたリポジトリは拒否します</sub></td>
  </tr>
  <tr>
    <td><img src="screenshots/19-stage18-virtio-net.png" alt="virtio-net で受信パケットを 4 CPU に分散"></td>
    <td><img src="screenshots/01-uefi-shell.png" alt="UEFI 起動ログ、プロセス、ping、ディスク"></td>
  </tr>
  <tr>
    <td align="center"><sub>virtio-net が受信パケットを 4 CPU に分散します</sub></td>
    <td align="center"><sub>UEFI 起動、プロセス、ping、再起動しても残るディスク</sub></td>
  </tr>
</table>

## 構成

```mermaid
flowchart TB
  subgraph user["ユーザー空間 (リング 3)"]
    rust["Rust 製の Ferrox ツール<br/>fsh · pkg · svd · svc"]
    linux["Linux プログラム (musl、静的・動的リンク)<br/>bash · sudo · nano · man · BusyBox · Lua · pigz · 自分の C コード"]
  end
  subgraph kernel["Ferrox カーネル (Rust)"]
    abi["Ferrox システムコール · Linux x86_64 システムコール"]
    core["プロセスとスレッド · CPU ごとのスケジューラー · 仮想メモリ (W^X, ASLR)"]
    io["VFS · /disk の MyFS v2 · /proc · tty と pty · TCP/IP · AF_UNIX · シグナル · epoll"]
    drv["virtio-net · e1000 · ATA · キーボード · フレームバッファー · APIC と MSI-X"]
  end
  rust --> abi
  linux --> abi
  abi --> core --> io --> drv
```

## 正直な制限

Ferrox は学びながら作っている趣味のプロジェクトで、まだ Linux の代わりにはなりません。

- **QEMU でしか試していません。** 実機の PC で USB から起動する方法は書いてありますが、実機では確認していません。
- **テキスト画面のみです。** グラフィックスとマウスはまだありません。ハングルなどは画面に表示されますが（段階 37）、キーボードで入力するための入力メソッドはまだありません。
- **動的リンクは musl のものだけです。** glibc でビルドしたプログラム (多くの Linux ディストリビューション) と IPv6 はまだです。
- **一部はまだ BusyBox です。** bash、nano、man、sudo、git、Python、GNU coreutils (`ls`、`cp`、`sort` …) は本物ですが、`grep`、`sed`、`awk`、`find`、`tar` とシェル `/bin/sh` は BusyBox 版なので、GNU のまれなオプションはないことがあります。
- **停電で直前 1 秒ほどを失うことがあります。** ジャーナル（段階 55）により `/disk` の名前とフォルダーは壊れず、取り消し履歴も残りますが、同期していない直前 1 秒ほどのファイル内容は失われることがあります。`/disk` のファイルは 1 つ 4 GiB までです。
- **画面は 1 つ、パスワードは公開されています。** QEMU の画面か SSH でログインします (2 つ目の端末はまだ)。初期パスワードは公開されていて (SSH は 127.0.0.1 にだけ開いています)、HTTPS の証明書は自己署名で、ssh と時計のサービスはまだ root で動きます (Web サービスは段階 38 から `www-data`)。
- **ページフォールトはまだ巨大カーネルロックの下で処理します。** そのため fork を多用するサーバーは CPU を増やしてもあまり速くなりません。
- 性能の数字は KVM なしの QEMU で測りました。実機では異なります。

[ロードマップ](docs/ROADMAP.md) の次の予定: 本物の Alpine `apk` で試す、Tiny Core をそのまま起動、KVM 上で Tiny Core と並べて測る、性能。

## 51 段階で作った OS

1 コミットが 1 段階なので、何もないところから OS が育つ様子をそのまま追えます。コミットをクリックするとその時点のソース全体が見られます (`git checkout <コミット>` でも可)。各段階の詳しい解説は [docs/stages](docs/stages/README.md) にあります (韓国語)。

| 段階 | コミット | 追加したもの | 解説 |
|---|---|---|---|
| 1 | [`070d605`](https://github.com/bgm5768/ferrox/tree/070d605558494e8026294f48614b875746fe04f0) | BIOS 起動、VGA テキスト出力、シリアルログ | コミット内 |
| 2 | [`ad24319`](https://github.com/bgm5768/ferrox/tree/ad243192b1acb8302afa461e4d3301961add2bc2) | CPU 例外、タイマー・キーボード割り込み、ページングとカーネルヒープ | コミット内 |
| 3 | [`46e374c`](https://github.com/bgm5768/ferrox/tree/46e374c7aba17f96ce01c13cff709d043c6a2a75) | マルチタスク: タスクスタック、コンテキストスイッチ、タイマースケジューラー | コミット内 |
| 4 | [`ec841c9`](https://github.com/bgm5768/ferrox/tree/ec841c9be1a510ac6d7e22cf729fdaf36c3dd932) | ユーザーモード (リング 3) のプログラムとシステムコール | [段階 4](docs/stages/stage-04.md) |
| 5 | [`839c57c`](https://github.com/bgm5768/ferrox/tree/839c57ca58895814082c97db28c5680f254f67b3) | ATA ディスクドライバーと再起動後も残るファイルシステム | [段階 5](docs/stages/stage-05.md) |
| 6 | [`e762793`](https://github.com/bgm5768/ferrox/tree/e762793de77b2fa6e7921220711d2f86f460ef72) | e1000 ネットワークカードと自作の TCP/IP スタック | [段階 6](docs/stages/stage-06.md) |
| 7 | [`16ab210`](https://github.com/bgm5768/ferrox/tree/16ab210750a3b74ccb72f7e4f8543f0b419cfb4b) | UEFI 起動とピクセル単位のフレームバッファーコンソール | [段階 7](docs/stages/stage-07.md) |
| 8 | [`303f87f`](https://github.com/bgm5768/ferrox/tree/303f87f284436d87c69fa9c924e19728b129ffec) | fork (コピーオンライト)、exec、waitpid、パイプと新しいシェル | [段階 8](docs/stages/stage-08.md) |
| 9 | [`b37b418`](https://github.com/bgm5768/ferrox/tree/b37b418ea939a323bc69e08371bfddbf034b3753) | パッケージマネージャー: sbrk とユーザーヒープ、`.mpk` 形式、`pkg` | [段階 9](docs/stages/stage-09.md) |
| 10 | [`cc09763`](https://github.com/bgm5768/ferrox/tree/cc09763394d30778dd6aa032f59514e403d22f7e) | Ed25519 パッケージ署名、鍵の交換、ロールバック防止 | [段階 10](docs/stages/stage-10.md) |
| 11 | [`9005af3`](https://github.com/bgm5768/ferrox/tree/9005af3309fccfa972224e652f5e1253163188cd) | Linux x86_64 システムコール互換: musl 静的 C プログラムと Lua 5.4 | [段階 11](docs/stages/stage-11.md) |
| 12 | [`e174eae`](https://github.com/bgm5768/ferrox/tree/e174eae3d2f12f6987f8f91498b54a621194f7f9) | POSIX シグナル、Linux TCP/UDP ソケット、BusyBox wget/nc/httpd | [段階 12](docs/stages/stage-12.md) |
| 13 | [`c1382a5`](https://github.com/bgm5768/ferrox/tree/c1382a57e47302894f0c5acf48279a25f080b9d1) | Linux スレッド (clone、futex) と pigz 2.8 | [段階 13](docs/stages/stage-13.md) |
| 14 | [`11608ce`](https://github.com/bgm5768/ferrox/tree/11608ce52ff121c38f792fd460e8de0c71e6ca95) | SMP、epoll、サービスマネージャー `svd`、W^X、ASLR、SMEP、UMIP | [段階 14](docs/stages/stage-14.md) |
| 15 | [`f45ea6b`](https://github.com/bgm5768/ferrox/tree/f45ea6b2d68c94a5e8460051ba19fb20a4fd06df) | 巨大カーネルロックの分割、ロック順序チェッカーと `lockstat` | [段階 15](docs/stages/stage-15.md) |
| 16 | [`2d021b3`](https://github.com/bgm5768/ferrox/tree/2d021b37544637f55aabef173c2f6f654246ccb7) | CPU ごとの実行キューとワークスティーリング | [段階 16](docs/stages/stage-16.md) |
| 17 | [`c2ecdf0`](https://github.com/bgm5768/ferrox/tree/c2ecdf0f7ceb4a655740663985f9fa870427162d) | TCP 接続ごとのロックとソケットごとの起床 | [段階 17](docs/stages/stage-17.md) |
| 18 | [`c77b666`](https://github.com/bgm5768/ferrox/tree/c77b666b0cb5306f0280e5cfa645bcd036961ad4) | マルチキューの virtio-net で受信を複数 CPU に分散 | [段階 18](docs/stages/stage-18.md) |
| 19 | [`e1177a9`](https://github.com/bgm5768/ferrox/tree/e1177a91da892aaabf7a9913ff4a3ea95ab20040) | Linux の基本コマンド: BusyBox と ash、tty、権限、リンク、`/proc` | [段階 19](docs/stages/stage-19.md) |
| 20 | [`8a60121`](https://github.com/bgm5768/ferrox/tree/8a60121784d324b3f3427e9dc6722949d39e76fa) | ログイン、root、setuid、`su`、`sudo`、本物の bash、nano、`man`、疑似端末、AF_UNIX ソケット | [段階 20](docs/stages/stage-20.md) |
| 21 | [`a408edf`](https://github.com/bgm5768/ferrox/tree/a408edf2c2fc985c410b686e8852ad02d93f3063) | SSH サーバーとクライアント (dropbear)、scp と SFTP、mbedTLS による HTTPS サーバー、Mozilla のルート証明書を使う curl | [段階 21](docs/stages/stage-21.md) |
| 22 | [`93e5368`](https://github.com/bgm5768/ferrox/tree/93e53687557288d0bbe00f8512d0738841f7ae65) | ファームウェアもブートローダーもなしで起動 (PVH、QEMU microvm)、カーネルが測る起動時間とメモリ | [段階 22](docs/stages/stage-22.md) |
| 23 | [`e284cbd`](https://github.com/bgm5768/ferrox/tree/e284cbd8488f97930baa220a0d5b01e6ab3e52a8) | Firecracker のような microVM: virtio-mmio ネットワーク、ACPI なしで MP テーブルから CPU を検出、RTC なしで起動、シリアルコンソールでログイン、コマンドラインの `ip=` と `ferrox.time=` | [段階 23](docs/stages/stage-23.md) |
| 24 | [`e545181`](https://github.com/bgm5768/ferrox/tree/e5451818a6423678dfa91ac236328a3f838a3a60) | PCI と virtio-mmio の virtio-blk ディスクで microVM でも `/disk` にファイルを保存、ATA と virtio-blk を一つのディスク層に、ACPI なしで `poweroff` により VM を終了 | [段階 24](docs/stages/stage-24.md) |
| 25 | [`dc16751`](https://github.com/bgm5768/ferrox/tree/dc16751e47efbee3bb86886ffba03d6e081db527) | PIT と PIC のないマシン（Cloud Hypervisor など）で起動：ローカル APIC タイマー、I/O APIC 割り込み、PIT なしで TSC を測定、ACPI FADT で `poweroff` | [段階 25](docs/stages/stage-25.md) |
| 26 | [`f987b64`](https://github.com/bgm5768/ferrox/tree/f987b641cda7d357606e657b85c704a68a30907d) | 動的リンク: カーネルが musl のローダー `/lib/ld-musl-x86_64.so.1` を一緒に読み込み、`/lib` の共有ライブラリ、`dlopen`、`ldd`、setuid プログラムの `AT_SECURE` | [段階 26](docs/stages/stage-26.md) |
| 27 | [`f8ce86a`](https://github.com/bgm5768/ferrox/tree/f8ce86a1a40a43d4b6ae4bcf88b86eafa7d81f50) | git 2.43 と Python 3.12 (sqlite3、ctypes、asyncio、multiprocessing) をそのまま実行。本物の共有メモリ: `mmap` の `MAP_SHARED`、プロセス間の futex、`/dev/shm` | [段階 27](docs/stages/stage-27.md) |
| 28 | [`163d197`](https://github.com/bgm5768/ferrox/tree/163d1978f10295b5a46ceb67fc293d33eee12e0d) | GNU coreutils 9.7 (`ls`、`cp`、`sort`、`date`、`df` など約 90) を 1 つのプログラムと名前ごとのリンクで。カーネルに `eventfd`、`/proc/self/mountinfo` | [段階 28](docs/stages/stage-28.md) |
| 29 | [`256b398`](https://github.com/bgm5768/ferrox/tree/256b398488e1af67c91516765bd1d1241c11dc35) | ホストに時計を合わせる: `ferrox.ntp=` で起動時に `sntp` と `ntpd`、`adjtimex`・`clock_adjtime`、ナノ秒の時計、KVM では kvmclock の壁時計 | [段階 29](docs/stages/stage-29.md) |
| 30 | [`cf9f88e`](https://github.com/bgm5768/ferrox/tree/cf9f88e0d489f35e4cd6dc7eff44cbe982c7af56) | カーネルの監査記録: プログラムの起動・ファイルの変更・ネットワーク接続を 1 行ずつ JSON で、`/proc/audit` と 2 つ目のシリアルポートで VM の外へ、止められない | [段階 30](docs/stages/stage-30.md) |
| 31 | [`79795b3`](https://github.com/bgm5768/ferrox/tree/79795b3a83e1c22f5d3886651544615aee4c2dd0) | Python・git・pip に TLS: Python 内の OpenSSL 3.5（`ssl`、`urllib` の https）、git の https clone、pip 24.0、`openssl` コマンド | [段階 31](docs/stages/stage-31.md) |
| 32 | [`c1f005a`](https://github.com/bgm5768/ferrox/tree/c1f005a0bfce84ae7da7ea6c153b6c658f00b470) | ディスクをルートに（`root=/dev/vda`、initrd なし、変更は再起動後も残る）、`mount`・`umount`（tmpfs、bind、読み取り専用の再マウント、`vda`・`vdb`… 複数ディスク）、大きくなったブロックキャッシュと先読み | [段階 32](docs/stages/stage-32.md) |
| 33 | [`d1e89ef`](https://github.com/bgm5768/ferrox/tree/d1e89ef94dbbd2872c935e0c040cd4474efa6f7a) | メモリ不足とリソース制限: 最もメモリを使うプロセスを終わらせる OOM killer（`oom_score_adj`、`dmesg`・監査記録）、アドレス空間・開いたファイル・ファイルサイズ・CPU 時間・プロセス数の `setrlimit`・`prlimit64` 制限、`/proc/<pid>/limits` | [段階 33](docs/stages/stage-33.md) |
| 34 | [`3e58f09`](https://github.com/bgm5768/ferrox/tree/3e58f09147cfac4c021902d58e770bdaffa8324b) | イベントループと複数プロセスのプログラム向けの Linux システムコール：`timerfd`、`signalfd`、`inotify`、`memfd_create`、`waitid`、`preadv`・`pwritev`、`copy_file_range`、`close_range`、System V の共有メモリ・セマフォ・メッセージキュー（`ipcs`、`/proc/sysvipc`） | [段階 34](docs/stages/stage-34.md) |
| 35 | [`0fc908c`](https://github.com/bgm5768/ferrox/tree/0fc908cc3155ad3992847b8e6b586f7b0e7e364b) | IPv6：リンクローカル・SLAAC アドレス、近隣探索、`ping6`、デュアルスタックと `IPV6_V6ONLY` に対応した `AF_INET6` の TCP・UDP ソケット、`/proc/net/if_inet6`、`ip -6` | [段階 35](docs/stages/stage-35.md) |
| 36 | [`b963c93`](https://github.com/bgm5768/ferrox/tree/b963c93856ae92bfd8165abd4bca0a62aa06f4b9) | `/sys`（CPU、ネットワークカードと統計、ディスク、時計チップ）、`/dev/rtc0` と `hwclock` | [段階 36](docs/stages/stage-36.md) |
| 37 | [`83741c3`](https://github.com/bgm5768/ferrox/tree/83741c320a47a412172ccaecf31dd31f5a675afb) | 画面にハングル: UTF-8 コンソール、GNU Unifont（約 6 万字）、musl の `wcwidth` と同じ数え方の 2 桁の全角文字、`/proc/console`、`iutf8` | [段階 37](docs/stages/stage-37.md) |
| 38 | [`4dd65a9`](https://github.com/bgm5768/ferrox/tree/4dd65a916140f488dc901e20b36a45589a8c79ae) | プロセスごとの権限: セッションごとに 1 つのポリシーファイルで読み書きできるパス、実行できるプログラム、接続先とポートを決め、カーネルが守る（root でも外せない）、`sandbox`、Web サーバーは `www-data` で | [段階 38](docs/stages/stage-38.md) |
| 39 | [`69d7496`](https://github.com/bgm5768/ferrox/tree/69d749688b0fb99a848c42859df137b00fce841c) | 2 つのエディション: コア版 (BusyBox と Ferrox のツール、ルートファイルシステム 2.53 MB) とフル版、コア版向けの大きなプログラムの署名付き `pkg` パッケージ、テスト用プログラムはテスト用イメージだけに、`tools/size_report.py` | [段階 39](docs/stages/stage-39.md) |
| 40 | [`cba54eb`](https://github.com/bgm5768/ferrox/tree/cba54eb593b0d0e395efc271d9e45b9eea365bac) | メモリ：カーネルヒープは必要なときだけ増え、大きなブロックはメモリを返し、initrd のファイルはその場で読み、`/tmp` は RAM の半分まで。コア版 48 MB、フル版 128 MB で起動 | [段階 40](docs/stages/stage-40.md) |
| 41 | [`7b7c324`](https://github.com/bgm5768/ferrox/tree/7b7c3241c2fb3bbddd2955c37ed9f2adced2f7ed) | Linux の基本：起動時の syslogd・klogd・crond（`/var/log/messages`、crontab）、IANA タイムゾーンデータ（`/usr/share/zoneinfo`）、カーネルコマンドラインの `ferrox.tz=` | [段階 41](docs/stages/stage-41.md) |
| 42 | [`eced62f`](https://github.com/bgm5768/ferrox/tree/eced62fbed980110bbc297a1f66f705892fe5003) | 配布ファイル：カーネルが展開する xz の initrd、1.50 MB の release カーネル（カーネル内はハングルとラテン文字のフォントだけ、完全なフォントはフル版の initrd に）、microVM 用のカーネルと initrd の 2 ファイル（コア版 2.57 MB）と BIOS・UEFI で起動する ISO（コア版 3.61 MB）、`tools/mkdist.py` | [段階 42](docs/stages/stage-42.md) |
| 43 | [`d6440d7`](https://github.com/bgm5768/ferrox/tree/d6440d7769a9366a9b17e29abc2e92158d16a97d) | `chroot`、ファイル全体のロック（`flock`）、Alpine の `apk` が使うシステムコール、カーネルが実パスで記憶。本物の `apk` ではまだ試していません | [段階 43](docs/stages/stage-43.md) |
| 44 | [`970010b`](https://github.com/bgm5768/ferrox/tree/970010b5a2ea53d317f17620cb8ac727689f4fc3) | 起動の高速化：自己テストは求められたときだけ、短いタイマー較正、バックグラウンドの DHCP、速くなった xz 展開。ディスク書き込み中も時計が遅れない | [段階 44](docs/stages/stage-44.md) |
| 45 | [`ea0c7ea`](https://github.com/bgm5768/ferrox/tree/ea0c7ea65680e6010bcb32ca22568202a06d5fed) | 重複の削減：OpenSSL・libcurl・zlib を 1 組に、同じライブラリのページをプロセス間で共有、フル版 50.6 MB → 42.7 MB、メモリが尽きたら使いすぎたプログラムだけを終了 | [段階 45](docs/stages/stage-45.md) |
| 46 | [`4d8fddd`](https://github.com/bgm5768/ferrox/tree/4d8fdddd05c61eec617fb65aa951ea1cab9fc9d7) | Linux 互換性の測定：Ubuntu 24.04 のプログラム 50 個を無改造で動かし、48 個が Linux と同じ結果。全システムコールの表（[SYSCALLS.md](docs/SYSCALLS.md)）。glibc プログラムのスレッド、gdb、制限と権限、大きなフォルダー、1,024 タスクを修正 | [段階 46](docs/stages/stage-46.md) |
| 48 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | Linux 機能の追加：`seccomp`、マウント・IPC 名前空間、`ptrace`（strace、gdb）、POSIX タイマーとメッセージキュー、`pidfd`、拡張属性 | [段階 48](docs/stages/stage-48.md) |
| 50 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | 直前のコマンドの取り消し：コマンドごとのファイル変更をカーネルが記録し、`undo` で戻し、`undo redo` でやり直す | [段階 50](docs/stages/stage-50.md) |
| 51 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | 署名されたプログラムだけを実行：`off`・`log`・`enforce` を VM 全体または 1 つの作業（`sandbox -S`）に設定。署名のない機械語はどの経路でも実行できない | [段階 51](docs/stages/stage-51.md) |
| 52 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | 秘密鍵はホストに：手元の PC のプロキシが許可したリクエストにだけ本物の API キーを入れ、VM には代わりのトークンだけが見える | [段階 52](docs/stages/stage-52.md) |
| 53 | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) | vsock でホストから VM を操作：Python SDK と `ferrox` コマンドでプログラム実行、ファイル転送、取り消し。ネットワークなしでも動く | [段階 53](docs/stages/stage-53.md) |
| 54 | [`8069cab`](https://github.com/bgm5768/ferrox/tree/8069cabde5d1ef1dcf4b1b4f9c2ed06f149de859) | ディスク書き込みの高速化: `/disk` に書いた内容をメモリにまとめ、約 1 秒後に大きな要求で書き出します。IDE ディスクは DMA を使います。4 MiB の書き込みは 1.3 MB/s から約 22 MB/s になり、大きな書き込み中も他のプログラムが動きます。`fsync` と `O_SYNC` はファイルごとに守られます | [段階 54](docs/stages/stage-54.md) |
| 55 | [`314bc92`](https://github.com/bgm5768/ferrox/tree/314bc9204476e076c52c29cf418b79ff0233d550) | 停電しても壊れないファイル: ジャーナルにより `/disk` の名前とフォルダーの変更は、すべて行われるか、まったく行われないかのどちらかです。取り消し履歴もディスクに残るので、再起動や停電の後でも `undo` が使え、途中で切れたコマンドは `undo list` に表示されます | [段階 55](docs/stages/stage-55.md) |

さらに読む (韓国語): [ロック設計](docs/LOCKING.md) · [ロードマップ](docs/ROADMAP.md)

## フィードバック

バグ報告、質問、アイデアは [Issues](https://github.com/bgm5768/ferrox/issues) へどうぞ。面白いと思ったら ⭐ をいただけると、ほかの人が見つけやすくなります。

## ライセンス

Ferrox 自身のコードは [MIT ライセンス](LICENSE) です。以下のサードパーティーのコードはこれに含まれず、それぞれのライセンスに従います。

### 同梱しているサードパーティーのコード

改変していない元のソース、またはそこからビルドしたファイルです。

- **BusyBox 1.36.1** (`c/busybox/busybox`): GNU GPL バージョン 2。ソースの入手先、設定ファイル、ビルド方法は `c/busybox/` にあります。
- **Lua 5.4.6** (`c/lua/`、`c/prebuilt/lua`): MIT ライセンス、Copyright © 1994–2023 Lua.org, PUC-Rio。全文は `c/lua/src/lua.h` の末尾にあります。
- **GNU bash 5.3 と GNU nano 9.3** (`c/ports/bin/`): GNU GPL バージョン 3 以降。nano には ncurses 6.5 (MIT/X11) が含まれます。ソースの入手先とビルド方法は `c/ports/` にあります。
- **mandoc 1.14.6 と sudo 1.9.17p2** (`c/ports/bin/`): ISC ライセンス (一部 BSD、zlib)。mandoc には zlib 1.3.1 が含まれます。`c/ports/README.md` を参照してください。
- **dropbear 2026.95、OpenSSH 10.2p1 の sftp-server、mbedTLS 3.6.7、curl 8.23.0** (`c/ports/bin/`): MIT 形式 (dropbear、curl)、BSD (sftp-server)、Apache-2.0 (mbedTLS)。ルート証明書のバンドルは Mozilla のリスト (MPL 2.0) から作ります。`c/ports/README.md` を参照してください。
- **pigz 2.8 と zlib 1.3.1** (`c/pigz/pigz`): zlib ライセンス。詳しくは `c/pigz/README.md` を参照してください。
- **フォント** (`kernel/src/font.rs`): `kernel/src/FONT-LICENSE.txt` を参照してください。
- **Unifont** (`c/fonts/unifont.bin`、段階 37。カーネル内のハングル・ラテン部分は `kernel/src/unifont-ko.bin`、段階 42): GNU Unifont 15.1.01 のグリフで、SIL Open Font License 1.1 です。`c/fonts/UNIFONT-LICENSE.txt`（`kernel/src/UNIFONT-LICENSE.txt` と同じ）を参照してください。文字幅の表は musl (MIT) 由来です。`kernel/src/WCWIDTH-LICENSE.txt` を参照してください。
