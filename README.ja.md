<div align="center">

# Composter

### Java 版・統合版のクロスプレイと公開 Bukkit API に対応する Rust 製 Minecraft サーバー

<p>
  <img src="https://img.shields.io/badge/Rust-2024%20Edition-CE422B?style=for-the-badge&logo=rust&logoColor=white" alt="Rust 2024 Edition" />
  <img src="https://img.shields.io/badge/Java%20Edition-26.3%20(777)-2EA043?style=for-the-badge" alt="Java Edition 26.3" />
  <img src="https://img.shields.io/badge/Bedrock-1.26.60%20%2F%201.26.70-1F6FEB?style=for-the-badge" alt="Bedrock 1.26.60 / 1.26.70" />
  <img src="https://img.shields.io/badge/Spigot--API-26.3%20(Java%2025)-E3B341?style=for-the-badge&logo=openjdk&logoColor=black" alt="Spigot API 26.3" />
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/License-Apache%202.0-blue?style=for-the-badge" alt="Apache-2.0 License" />
  </a>
</p>

<p>
  <a href="https://github.com/MAIOTAchannel/Composter/releases"><img src="https://img.shields.io/github/v/release/MAIOTAchannel/Composter?include_prereleases&amp;label=release" alt="Release" /></a>
  <a href="https://github.com/MAIOTAchannel/Composter/actions/workflows/ci.yml"><img src="https://github.com/MAIOTAchannel/Composter/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI" /></a>
  <a href="https://github.com/MAIOTAchannel/Composter/releases"><img src="https://img.shields.io/github/downloads/MAIOTAchannel/Composter/total?label=downloads" alt="Downloads" /></a>
</p>
<p>
  <a href="https://maiotachannel.github.io/Composter/ja/">公式サイト</a> ·
  <a href="docs/wiki/Home.md">導入と設定</a> ·
  <a href="https://github.com/MAIOTAchannel/Composter/discussions">Discussions</a> ·
  <a href="CHANGELOG.md">変更履歴</a>
</p>

<p>
  <a href="PUBLIC_BUILD.md"><strong>ビルド手順</strong></a>
  &nbsp;•&nbsp;
  <a href="bridge/README.md">Bukkit ブリッジ</a>
  &nbsp;•&nbsp;
  <a href="#quick-start">クイックスタート</a>
  &nbsp;•&nbsp;
  <a href="#features">機能一覧</a>
  &nbsp;•&nbsp;
  <a href="#architecture">アーキテクチャ</a>
  &nbsp;•&nbsp;
  <a href="#verification">検証状況</a>
</p>

<p>
  <a href="README.md">English</a> &nbsp;|&nbsp; <strong>日本語</strong>
</p>

</div>

Composterは、Rustで実装したスタンドアロンのMinecraftサーバーです。Java版と統合版が別の変換プロキシを介さず、同じワールドで遊べる構成を目指しています。内蔵JVMを有効にすると、公開Bukkit APIを使うプラグインも動かせます。地形・構造物・ゲーム内の挙動・Anvilセーブ形式は、独自レイアウトや別の挙動で置き換えずに、バニラと互換にする方針です。

> [!IMPORTANT]
> Composter はソースコードを公開しています。ビルドには、手元で用意した公式ゲーム JAR とローカルで生成した参照データが必要です。クライアントとプラグインの互換性試験については、検証状況を参照してください。

---

## 📦 対応目標

| 対象 | バージョン | プロトコル | トランスポート / ランタイム |
| :--- | :--- | :--- | :--- |
| **Java Edition** | `26.3` | `777` | TCP（Mojang 認証・暗号化・zlib 圧縮・Velocity Modern Forwarding） |
| **Bedrock Edition** | `1.26.60` / `1.26.70` | `2225` / `2259` | **NetherNet**（デフォルト: TCP シグナリング + UDP WebRTC/ICE/DTLS）および従来の **RakNet** UDP |
| **Spigot / Bukkit プラグイン** | `26.3-R0.1-SNAPSHOT` | — | JNI 経由の組み込み **Java 25** JVM（`bridge/`、公開 `org.bukkit.*` API のみ。CraftBukkit・NMS・Paper 固有 API は対象外） |

---

<a id="quick-start"></a>

## 🚀 クイックスタート

### [v0.1.1 プレビュー版をダウンロード](https://github.com/MAIOTAchannel/Composter/releases/tag/v0.1.1)

[Windows x64 (ZIP)](https://github.com/MAIOTAchannel/Composter/releases/download/v0.1.1/composter-0.1.1-windows-x86_64.zip) · [Linux x86_64 (tar.gz)](https://github.com/MAIOTAchannel/Composter/releases/download/v0.1.1/composter-0.1.1-linux-x86_64.tar.gz) · [SHA-256](https://github.com/MAIOTAchannel/Composter/releases/download/v0.1.1/SHA256SUMS.txt)

書き込み可能な新しいフォルダーに展開し、Windowsでは `.\composter-server.exe`、Linuxでは `./composter-server` を実行します。新しいテスト用ワールドを使用し、終了時は `stop` と入力してください。Bukkitブリッジと公式ゲームJARは別途用意してください。

### ソースからビルド

Rust/Cargo（stable）、Python 3.12以上、Git、JDK 25が必要です。Bukkitブリッジを使う場合はMavenも用意してください。先に[ビルド手順](PUBLIC_BUILD.md)に沿って、公式Java 26.3サーバーJAR、指定バージョンの生成ツール、統合版向けの参照入力を配置してください。クローンだけではビルドできません。

```sh
git clone https://github.com/MAIOTAchannel/Composter.git
cd Composter
python -I tools/prepare_java_reference.py
python -I tools/prepare_reference_data.py
cargo build --release --locked -p composter-server
```

サーバーは作業ディレクトリを分けて起動します。Windows（PowerShell）の場合：

```powershell
New-Item -ItemType Directory -Force run | Out-Null
Set-Location run
..\target\release\composter-server.exe
```

Linuxでは必要に応じて `python3` を使い、`mkdir -p run && cd run && ../target/release/composter-server` で起動します。

- 初回起動時に `server.toml` が作られます。標準の接続先はJava版 `127.0.0.1:25565`、統合版 `127.0.0.1:19132` です。公式クライアントを受け付けるときはオンラインモードを維持し、外部接続は必要な場合だけ許可してください。
- バニラの構造物テンプレートを使うには、[ビルド手順](PUBLIC_BUILD.md)のとおり、`[world].vanilla_jar` に手元のJARを指定します。サーバー一覧に表示されるだけでは、地形生成の確認にはなりません。
- Bukkit ブリッジを使う場合は、リポジトリ直下で `cargo xtask build-bridge --out run` を実行してからサーバーを起動します。
- まず使い捨てのワールドで試し、既存ワールドは移行前にバックアップしてください。終了時はコンソールで `stop` を入力します。プラグインは[ブリッジの手順](bridge/README.md)に沿って導入し、起動ログでロード結果を確認してください。

---

<a id="features"></a>

## ✨ 機能一覧

主な実装範囲です。バニラとの一致や対象バージョンでの動作を実測した条件は [検証状況](#verification) を参照してください。

<details open>
<summary><strong>🔌 プロトコル・ネットワーク・セキュリティ</strong></summary>

- **Java Edition 26.3（プロトコル 777）** — サーバーリスト Ping、暗号化、圧縮、レジストリ・タグ。
- **Bedrock Edition（プロトコル 2225 / 2259）** — 複数バージョンの接続、サブチャンク要求、Blob キャッシュ。
- **トランスポート** — Bedrock **NetherNet**（デフォルト）および **RakNet** UDP、さらに分離検証用の `nethernet-loopback` プロファイル（[NETHERNET.md](crates/composter-server/NETHERNET.md)）
- **認証・アクセス制御** — デフォルトでオンラインモード（Mojang セッション認証・Xbox Live 認証）、オフラインモード、ホワイトリスト、IP 接続制限
- **プロキシ・RCON** — VelocityMC Modern Forwarding（HMAC-SHA256 `velocity:player_info`）、Source RCON（`[rcon]`）
- **Java Secure Chat** — ローカル固定の Minecraft Services 公開鍵による署名検証およびオプトイン署名チャット中継
- **公式クライアント検証** — 対象バージョンすべてのログインからプレイまでの通し試験は未完了です。

</details>

<details open>
<summary><strong>🌍 ワールド・地形生成・永続化</strong></summary>

- **プロシージャルワールド生成** — オーバーワールド、ネザー、ジ・エンドのシードに基づく地形生成。
- **構造物生成** — 村、要塞、ネザー要塞、海底神殿、森の洋館、トライアルチャンバー、難破船など。`[world].vanilla_jar` にローカルのテンプレート用 JAR を指定して使います。
- **Anvil 保存** — `level.dat`、リージョン、エンティティ、ブロックエンティティ、プレイヤーデータ、統計、進捗、スケジュールされたティックとコマンド。
- **マルチワールド対応** — オーバーワールド・ネザー・ジ・エンドに加え、`Server.createWorld(WorldCreator)` によるプラグインからの動的ワールド作成
- **ワールドシステム** — ライティング、天候・雷、ワールドボーダー、ポータル、スポーン保護。

</details>

<details open>
<summary><strong>🎮 ゲームプレイ・レッドストーン・エンティティ・コマンド</strong></summary>

- **ブロック採掘・操作** — 道具に応じた採掘ドロップとブロックへの右クリック操作。
- **レッドストーン・ピストン** — ダスト、トーチ、リピーター、コンパレーター、オブザーバー、日照センサー、ホッパー、ドロッパー、ディスペンサー、ピストンのアニメーションと押し出し。
- **クラフト・作業台** — 両版のサバイバルクラフト、かまど、燻製器、溶鉱炉、醸造台、エンチャント台、金床、砥石、製図台、石切台、鍛冶台。
- **モブ・AI・ボス** — 自然スポーン、経路探索、村人の取引、襲撃、乗り物、懐かせ、エンダードラゴン、ウォーデン、ウィザー。
- **クロスエディションスキン** — Java テクスチャの Bedrock 転送、Bedrock 間のスキン・マント同期、Bedrock スキンを Java 側へ表示するオプトイン MineSkin 署名（`[bedrock] sign_skins = true`）
- **コマンド・ゲームルール・データパック** — データパックの関数、タグ、ルートテーブル、進捗と統計。

</details>

<details open>
<summary><strong>🧩 Spigot / Bukkit プラグインブリッジ</strong></summary>

- **組み込み Java 25 JVM** — Rust ティックスレッド上で JNI を介してインプロセス実行（`composter-bukkit` + `bridge/`）
- **公開 Bukkit API** — 実装範囲と起動方法は [Bukkit ブリッジ](bridge/README.md) を参照してください。
- **主要サブシステム** — プラグインライフサイクル、コマンド、権限、スケジューラ、インベントリ/GUI、PDC、スコアボード、ボスバー、構造物生成フック、マルチワールド
- **外部プラグインの互換性** — 個別に確認したプラグインと範囲は [検証状況](#verification) に記載しています。
- **NMS / Paper 独自 API** *（対象外）* — `net.minecraft.*`、`org.bukkit.craftbukkit.*`、ProtocolLib、Paper 独自 API は設計上サポート対象外

</details>

---

## ⚙️ 主な設定

| 設定 | 内容 |
| --- | --- |
| `bind`、`online_mode` | Java版の待ち受けと既定の認証モード |
| `[bedrock]` | 統合版の待ち受け、`nethernet` / `raknet`、スキン署名 |
| `[world]` | 保存先、シード、生成方式、手元の構造物テンプレート用JAR |
| `[plugins]` | Javaの配置、ブリッジJAR、プラグインのフォルダ |
| `[velocity]`、`[rcon]` | 転送・リモートコンソール。どちらも標準では無効 |

開発時は参照ファイルの準備後に `cargo test --locked --workspace`、ブリッジ単体は `mvn -B -f bridge/pom.xml test` で実行できます。

---

<a id="architecture"></a>

## 🏗️ アーキテクチャ

ワールドおよびゲームプレイ状態はすべて単一の **ティックスレッド**（Bukkit のメインスレッドも兼ねる）が排他的に所有し、ネットワーク I/O は **Tokio** 上で非同期に動作して有界チャネル（`ClientAction` / `ViewUpdate`）経由で通信します。

```mermaid
flowchart LR
    Java["Java Edition"] -->|TCP| J["composter-java"]
    Bedrock["Bedrock Edition"] -->|NetherNet / RakNet| B["composter-bedrock"]
    J --> Core["composter-core / tick thread"]
    B --> Core
    Core --> World["Worldgen / Anvil"]
    Core -->|JNI| JVM["Java 25 / Bukkit bridge"]
    JVM --> Plugins["Bukkit plugins"]
```

<details>
<summary><strong>ワークスペース構成（16 Rust クレート + Java ブリッジ + xtask）</strong></summary>

| クレート / ディレクトリ | 役割 |
| :--- | :--- |
| `composter-server` | サーバー本体バイナリ、`server.toml`、コンソール、マルチワールド、RCON |
| `composter-core` | エディション非依存のゲーム状態、ティックループ、ゲームプレイ機構、セッション/拡張トレイト |
| `composter-java` / `composter-java-protocol` | Java `26.3`（`777`）フロントエンド、認証、暗号化、圧縮、パケットコーデック、生成テーブル |
| `composter-bedrock` / `composter-bedrock-protocol` | Bedrock `2225`/`2259` フロントエンド、パケットコーデック、Geyser ベースのブロック/バイオーム/アイテム対応表 |
| `composter-nethernet` / `composter-raknet` | Bedrock NetherNet（WebRTC/ICE/DTLS + TCP シグナリング）および RakNet UDP トランスポート |
| `composter-world` / `composter-worldgen` / `composter-anvil` | チャンク管理、バニラ互換を目指す地形・構造物生成、Anvil 永続化 |
| `composter-blocks` / `composter-data` / `composter-nbt` / `composter-skins` | ブロック/アイテム/エンティティデータ表、NBT コーデック、スキンキャッシュ・MineSkin クライアント |
| `composter-bukkit` + `bridge/` | 組み込み Java 25 JVM ホスト（JNI）および Java 側 Spigot / Bukkit API ブリッジ |
| `xtask/` | コード生成（`gen`、`gen-bedrock`、`gen-data`）、Anvil 検証、ブリッジビルド自動化 |

</details>

---

<a id="verification"></a>

## 🧪 検証結果と未検証の範囲

以下は各試験に使ったビルドと条件での結果です。すべてのチェックアウトに当てはまるわけではありません。

| 項目 | 確認した結果 | この試験では未確認 |
| --- | --- | --- |
| 統合候補 | 対象のRust試験58件、Bukkitブリッジ試験436件が合格。ローカル生成58ファイルのハッシュが比較対象と一致 | 同じ候補での全体試験 |
| 混合負荷 | 先行ビルドのループバック環境で、両版のプロトコルボット計20体が接続し、30分間20 TPSを維持 | 公式クライアントの認証、インターネット経由の遅延、本番の収容人数 |
| ワールド保存 | Composterが出力したAnvilを公式Java 26.3サーバーで開けること、平坦ワールドの往復と海底神殿の一部を確認 | 全シード、全ディメンション、すべての保存内容 |
| 外部プラグイン | Multiverseの平坦ワールド再読込、WorldGuardの保護、Chunkyの9チャンク生成・保存・再読込を個別に確認 | 各プラグインの全機能。WorldEditの編集、EssentialsX、LuckPermsには未解決項目あり |

対象3バージョンすべての公式クライアントでの通し試験、外部プラグインの受け入れ試験、耐久試験は完了扱いにしていません。手元で再実行できる範囲は[テスト手順](PUBLIC_BUILD.md#public-tests-and-optional-comparisons)を参照してください。

### 📊 過去の開発ビルドでの計測

以下は過去の開発ビルドでの測定値です。上の統合候補や現在の公開ソースとは検証条件が異なります。

| 指標 | 検証結果 | 計測条件 / 備考 |
| :--- | :--- | :--- |
| **30 分混合エディションベンチマーク** | **20.000 TPS** · 平均 **1.592 ms** MSPT · p99 **2.596 ms** | Java 10 + Bedrock 10 ボット、描画距離 10、ループバックフラットワールド |
| **Rust ワークスペーステスト** | **4,159 通過** / 0 失敗 | 85 スイート（`nethernet-interop` 有効）、Clippy 警告 `0` |
| **Bukkit ブリッジテスト** | **426 通過** / 0 失敗 | JDK 25 上の Maven JUnit 46 クラス |
| **採掘ドロップパリティ** | **205,760 / 205,760（100%）** | 全 1,286 ブロック × 5 ツール × 32 シード vs バニラ `26.3` |
| **コマンド構文パリティ** | **1,697 / 1,701（99.76%）** | 全 92 コマンドルート vs バニラ Brigadier パーサー（未分類差分 `0`） |
| **ワールド生成ブロックパリティ** | オーバーワールド **99.88%** · ネザー **99.86%** · エンド **100%** | 3 シード × 3 ディメンションの決定論的ブロック一致 |

---

## 📜 データ・プライバシー・貢献

- 統合版スキンをJava版に表示するためのMineSkin署名は標準で無効です。有効にすると対象の統合版スキン画像がMineSkinへ送信されます。外部送信しない場合は無効のまま使ってください。
- 参照入力、生成物、ワールド、ログ、認証情報をコミットしないでください。[貢献ガイド](CONTRIBUTING.md)と[脆弱性の非公開報告手順](SECURITY.md)も参照してください。
- [Rust側のライセンス](LICENSE)、[Bukkitブリッジのライセンス](bridge/LICENSE)、[Geyser由来素材の表記](crates/composter-bedrock/src/skin_geometry/SOURCE.md)を確認してください。これらの表記はMinecraftの素材を再配布する許可ではありません。
- Composterは独立したプロジェクトで、MojangやMicrosoftとは提携していません。

[旧版 Java クライアント向けの任意導入ゲートウェイと接続試験](docs/java-gateway.md)
