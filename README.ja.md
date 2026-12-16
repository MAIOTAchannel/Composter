# Composter

[English](README.md) · [ビルド手順](PUBLIC_BUILD.md) · [Bukkitブリッジ](bridge/README.md)

Composterは、Rustで実装したスタンドアロンのMinecraftサーバーです。Java版と統合版が別の変換プロキシを介さず、同じワールドで遊べる構成を目指しています。内蔵JVMを有効にすると、公開Bukkit APIを使うプラグインも動かせます。地形・構造物・ゲーム内の挙動・Anvilセーブ形式は、独自レイアウトや別の挙動で置き換えずに、バニラと互換にする方針です。

> [!IMPORTANT]
> ソースのみの公開候補です。本番サーバーの置き換えや、すべてのクライアント・プラグインとの完全互換は保証していません。公式ゲームJAR、ローカルで生成する大規模な参照データ、実行ファイルは同梱していません。

## 対応目標

| 対象 | バージョン | 接続・実行方式 |
| --- | --- | --- |
| Java版 | 26.3（プロトコル777） | TCP |
| 統合版（Bedrock） | 1.26.60 / 1.26.70（2225 / 2259） | 標準はNetherNet。UDPのRakNetも選択可能 |
| Bukkit / Spigot | 公開API 26.3-R0.1-SNAPSHOT | Java 25の内蔵JVM。CraftBukkit・NMS・Paper固有APIは対象外 |

## クイックスタート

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
- まず使い捨てのワールドで試し、既存ワールドは移行前にバックアップしてください。終了時はコンソールで `stop` を入力します。プラグインは[ブリッジの手順](bridge/README.md)に沿って導入し、起動ログでロード結果を確認してください。

## 主な設定

| 設定 | 内容 |
| --- | --- |
| `bind`、`online_mode` | Java版の待ち受けと既定の認証モード |
| `[bedrock]` | 統合版の待ち受け、`nethernet` / `raknet`、スキン署名 |
| `[world]` | 保存先、シード、生成方式、手元の構造物テンプレート用JAR |
| `[plugins]` | Javaの配置、ブリッジJAR、プラグインのフォルダ |
| `[velocity]`、`[rcon]` | 転送・リモートコンソール。どちらも標準では無効 |

開発時は参照ファイルの準備後に `cargo test --locked --workspace`、ブリッジ単体は `mvn -B -f bridge/pom.xml test` で実行できます。

## 構成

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

ワールドとゲームの状態はRustのティックスレッドが管理します。通信はTokioで処理し、プロトコル処理とゲーム本体は容量制限付きのチャネルでつなぎます。Bukkitブリッジはティックスレッドで動作します。統合版の接続方式は[NetherNetの設定](crates/composter-server/NETHERNET.md)を参照してください。

## 検証結果と未検証の範囲

以下は各試験に使ったビルドと条件での結果です。すべてのチェックアウトに当てはまるわけではありません。

| 項目 | 確認した結果 | この試験では未確認 |
| --- | --- | --- |
| 統合候補 | 対象のRust試験58件、Bukkitブリッジ試験436件が合格。ローカル生成58ファイルのハッシュが比較対象と一致 | 同じ候補での全体試験 |
| 混合負荷 | 先行ビルドのループバック環境で、両版のプロトコルボット計20体が接続し、30分間20 TPSを維持 | 公式クライアントの認証、インターネット経由の遅延、本番の収容人数 |
| ワールド保存 | Composterが出力したAnvilを公式Java 26.3サーバーで開けること、平坦ワールドの往復と海底神殿の一部を確認 | 全シード、全ディメンション、すべての保存内容 |
| 外部プラグイン | Multiverseの平坦ワールド再読込、WorldGuardの保護、Chunkyの9チャンク生成・保存・再読込を個別に確認 | 各プラグインの全機能。WorldEditの編集、EssentialsX、LuckPermsには未解決項目あり |

対象3バージョンすべての公式クライアントでの通し試験、外部プラグインの受け入れ試験、耐久試験は完了扱いにしていません。手元で再実行できる範囲は[テスト手順](PUBLIC_BUILD.md#public-tests-and-optional-comparisons)を参照してください。

## データ・プライバシー・貢献

- 統合版スキンをJava版に表示するためのMineSkin署名は標準で無効です。有効にすると対象の統合版スキン画像がMineSkinへ送信されます。外部送信しない場合は無効のまま使ってください。
- 参照入力、生成物、ワールド、ログ、認証情報をコミットしないでください。[貢献ガイド](CONTRIBUTING.md)と[脆弱性の非公開報告手順](SECURITY.md)も参照してください。
- [Rust側のライセンス](LICENSE)、[Bukkitブリッジのライセンス](bridge/LICENSE)、[Geyser由来素材の表記](crates/composter-bedrock/src/skin_geometry/SOURCE.md)を確認してください。これらの表記はMinecraftの素材を再配布する許可ではありません。
- Composterは独立したプロジェクトで、MojangやMicrosoftとは提携していません。
