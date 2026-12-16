# Composter · Server guide / サーバーガイド

[Windows & Linux downloads](https://github.com/MAIOTAchannel/Composter/releases) · [English](https://maiotachannel.github.io/Composter/) · [日本語](https://maiotachannel.github.io/Composter/ja/) · [Discussions](https://github.com/MAIOTAchannel/Composter/discussions)

## First start / 初回起動

1. Download the Windows x64 ZIP or Linux x86_64 tar.gz and SHA256SUMS.txt from the same release. Compare `Get-FileHash <archive>` or `sha256sum <archive>` against the matching entry.
   同じリリースのアーカイブとハッシュ一覧を取得し、値が一致することを確認します。
2. Extract into a new writable folder. Run `.\composter-server.exe` in PowerShell or `./composter-server` on Linux from that directory. The working directory determines where the configuration and world are saved.
   新規フォルダーで展開・起動してください。起動したディレクトリに設定とワールドを保存します。
3. Connect from the same PC. Java 26.3 uses `127.0.0.1:25565`. Bedrock 1.26.60 / 1.26.70 uses `127.0.0.1:19132`. Type `stop` and wait for shutdown before copying the world.
   初回は同じPCで接続確認し、バックアップは `stop` で終了してから取得してください。

## Configuration / 設定

Edit the generated `server.toml` with the server stopped. Restart from the same directory. Change existing entries rather than duplicating section names.
サーバー停止中に生成済みの項目を編集し、同じ場所で再起動します。セクションの二重定義に注意してください。

| Setting | Purpose / 用途 |
| --- | --- |
| `bind`, `online_mode` | Java address and authentication. Keep authentication on. / Javaの待ち受け先。認証は有効のまま使います。 |
| `[bedrock].bind`, `transport` | Bedrock endpoint. Default transport is NetherNet. / 統合版の接続先。標準はNetherNetです。 |
| `[world].dir` | World storage, initially `world`. Use a new directory for experiments. / 試験には新しい保存先を使います。 |
| `[world].vanilla_jar` | Local JAR for structure templates. See [input preparation](https://github.com/MAIOTAchannel/Composter/blob/main/PUBLIC_BUILD.md). / 構造物用JARは別途用意します。 |

## Bukkit plugins / プラグイン

The preview archives do not include the optional bridge. From a prepared source checkout with JDK 25, run `cargo xtask build-bridge --out run`. Place the resulting `bridge` folder in your server working directory. Set `JAVA_HOME` or `[plugins].java_home`. Install only trusted plugin JARs in `plugins/`. Restart and check the load log.

ブリッジは別途ビルドします。サーバー起動場所に `bridge/composter-bridge.jar` と `bridge/libs/` を置き、Java 25を指定します。信頼できるプラグインだけを `plugins/` に置き、起動ログで読み込みを確認します。公開Bukkit APIが対象です。NMS・CraftBukkit内部APIには対応していません。

[Bridge details](https://github.com/MAIOTAchannel/Composter/tree/main/bridge) · [Private vulnerability reports / 脆弱性の非公開報告](https://github.com/MAIOTAchannel/Composter/security/advisories/new)
