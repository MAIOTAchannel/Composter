# bridge（Bukkit API ブリッジ）

Spigot/Bukkit プラグイン（`org.bukkit.*` の公開 API だけを使うもの）を、サーバープロセス内の JVM で動かすための
Java 側の実装です。Rust 側は `crates/composter-bukkit` が JNI で JVM を起動し、このブリッジを呼びます。

- `net.minecraft.*`（NMS）や `org.bukkit.craftbukkit.*` を使うプラグインは対象外です。
- Bukkit API の jar（`org.spigotmc:spigot-api:26.3-R0.1-SNAPSHOT`）はリポジトリに含めず、ビルド時に取得します。
  プラグインの読み込み・コマンド・権限・設定・サービス・メッセンジャーは API 付属の実装
  （`SimplePluginManager`、`JavaPluginLoader` など）をそのまま使います。

## ビルド

前提: `.tools/jdk-25`（JDK 25）。Maven は `.tools/maven` に無ければ自動で取得します（SHA-512 を検証）。
システムには何もインストールしません。

```powershell
pwsh bridge/build.ps1          # 通常のビルド
pwsh bridge/build.ps1 -Clean   # クリーンビルド
```

生成物:

| パス | 内容 |
| --- | --- |
| `bridge/target/composter-bridge.jar` | ブリッジ本体 |
| `bridge/target/libs/` | Bukkit API と実行時依存 jar（クラスパスに追加される） |
| `bridge/test-plugin/target/composter-test-plugin.jar` | テスト用プラグイン（`cargo test -p composter-bukkit` が使う） |

ビルド手順の要点:

1. `gen/StubGenerator.java` が API の jar を反射で調べ、`Server`・`World`・`Player` などの実装用の基底クラス
   （全メソッドが `UnsupportedOperationException("… is not implemented by Composter")` を投げる）を
   `target/generated-sources/stubs` に生成します。生成物はコミットしません。
2. 手書きのクラス（`McsServer` など）は基底クラスを継承し、対応するメソッドだけを上書きします。
3. 実装済みメソッド数は `java -cp "target/composter-bridge.jar;target/libs/*" dev.composter.bridge.Coverage` で確認できます。

`src/main/resources/composter-blocks.tsv`（ブロック名と状態 ID の表）は
`cargo run -p composter-bukkit --features gen --bin gen-blocks` で `.reference/java-26.3/reports/blocks.json` から再生成します。

## 使い方（ホスト側）

`crates/composter-bukkit` の `BukkitExtension::new(BukkitConfig { … })` を、コアの `Extension` として渡します。
`java_home`、`bridge_jar`、`libs_dir`、`plugins_dir` を指定します（詳細は crate のドキュメント）。
Java やブリッジが無い場合は警告を出してプラグイン無しで動き続けます。

## 動作上の取り決め

- **コアの panic**: ネイティブ経由で到達したコアの panic は Java に握りつぶされません。`HostPanic`（`Error`）を投げ、
  Rust 側が最上位の Java 呼び出しの後で元の panic を再送出し、コア側の catch が拡張を無効化します。
- **スケジューラ**: 非同期タスクは 1 本のタイマーで計時し、上限なしのキャッシュ付きプールで実行します
  （長いタスクが他をブロックしません）。`runTaskTimer` の period 0 は毎 tick、負数は 1 回のみ（CraftBukkit と同じ）。
- **非同期スレッドから使える API**: `getOnlinePlayers`/`getPlayer(...)`/`Player.isOnline`/`getName`/`getUniqueId` は
  メインスレッドで更新するスナップショットを読みます。`sendMessage`（プレイヤー・コンソール）は次の tick に配送します。
  それ以外は非同期スレッドで `IllegalStateException` です。
- **チャット**: `AsyncPlayerChatEvent` の format と recipients を反映します。ブリッジが各受信者へ配送し、コンソールにも出力し、
  コアには「キャンセル済み」と報告します（二重送信を避けるため）。既定の見え方はコアの `<名前> 本文` と同じです。
- **`System.exit`**: JVM のシャットダウンフックがホストに正常停止を依頼し、最大 15 秒（`-Dmcs.exit.wait.ms=` で変更）待ちます。
  プラグインがティックスレッド上で呼んだ場合はそのスレッドが JVM 内で止まるため保存できず、時間切れになります。
  `Runtime.halt` は検知できません。

## ライセンス

このブリッジは GPLv3 の Bukkit API を実装しているため、**GPLv3** で配布します。
API の jar とソースはリポジトリに含めません。`composter-bukkit` の Rust コードは JVM を介してのみブリッジと接続します。
