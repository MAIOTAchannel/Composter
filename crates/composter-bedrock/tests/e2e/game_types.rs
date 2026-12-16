use super::*;
use composter_bedrock_protocol::packets::{SetDefaultGameType, SetPlayerGameType};

#[derive(Debug, PartialEq)]
enum Seen {
    World(i32),
    Own(i32),
    Player(i64, i32),
}

async fn check_change(
    a: &mut BedrockClient,
    b: &mut BedrockClient,
    name: &str,
    expected_a: &[Seen],
    expected_b: &[Seen],
) {
    a.send(Text::chat(".Alex", name)).await.unwrap();
    for (client, expected) in [(a, expected_a), (b, expected_b)] {
        let mut seen = Vec::new();
        until_text(client, &format!("<.Alex> {name}"), |p| match p {
            Packet::SetPlayerGameType(u) => seen.push(Seen::Own(u.game_type)),
            Packet::UpdatePlayerGameType(u) => {
                seen.push(Seen::Player(u.player_unique_id, u.game_type))
            }
            Packet::SetDefaultGameType(u) => seen.push(Seen::World(u.game_type)),
            _ => {}
        })
        .await;
        assert_eq!(seen, expected, "{name}");
    }
}

for_versions!(
    settings_game_mode_is_authoritative_and_shared,
    |server, protocol| {
        use Seen::*;
        tokio::time::timeout(Duration::from_secs(20), async {
            let (mut a, _) = server.join(protocol, "Alex").await;
            let (mut b, _) = server.join(protocol, "Visitor").await;
            let id = a.start_game.as_ref().unwrap().entity_runtime_id as i64;
            // A rejected UI edit is corrected only for its sender.
            a.send(SetPlayerGameType {
                game_type: game_mode::CREATIVE,
            })
            .await
            .unwrap();
            a.send(SetDefaultGameType {
                game_type: game_mode::CREATIVE,
            })
            .await
            .unwrap();
            check_change(&mut a, &mut b, "refused", &[Own(0), Player(id, 0)], &[]).await;
            assert!(server.core.console_command("op .Alex".into()));
            assert!(server.core.console_command("say ready".into()));
            a.recv_until(|p| text_of(p).filter(|s| s.contains("ready")).map(|_| ()))
                .await
                .unwrap();
            a.send(SetPlayerGameType {
                game_type: game_mode::CREATIVE,
            })
            .await
            .unwrap();
            check_change(
                &mut a,
                &mut b,
                "creative",
                &[Own(1), Player(id, 1)],
                &[Player(id, 1)],
            )
            .await;
            // Updating the world default does not change an existing player.
            a.send(SetDefaultGameType {
                game_type: game_mode::ADVENTURE,
            })
            .await
            .unwrap();
            check_change(&mut a, &mut b, "world", &[World(2)], &[World(2)]).await;
            a.send(SetPlayerGameType {
                game_type: game_mode::DEFAULT,
            })
            .await
            .unwrap();
            check_change(
                &mut a,
                &mut b,
                "inherit",
                &[Own(2), Player(id, 2)],
                &[Player(id, 2)],
            )
            .await;
            // Deprecated viewer values and undefined are not personal modes.
            for game_type in [-1, 3, 4] {
                a.send(SetPlayerGameType { game_type }).await.unwrap();
            }
            check_change(&mut a, &mut b, "ignored", &[], &[]).await;
            let (newcomer, _) = server.join(protocol, "Newcomer").await;
            let start = newcomer.start_game.unwrap();
            assert_eq!((start.world_game_mode, start.player_game_mode), (2, 2));
        })
        .await
        .unwrap();
    }
);
