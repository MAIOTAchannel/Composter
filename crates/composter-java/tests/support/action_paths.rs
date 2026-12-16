//! Player actions with tick-dependent effects. Uses a second, physically
//! distinct loopback player so an ACK alone cannot pass as a game effect.
use super::*;
use composter_java_protocol::codec::BlockPos;
use play::player_action as action;

async fn movement_effect(c: &mut Client, pos: BlockPos) -> (i32, i32) {
    timeout(WAIT, async {
        loop {
            let (id, data) = c.frame().await.unwrap();
            if id == pb::LEVEL_EVENT {
                let effect = play_out::LevelEvent::from_body(&data).unwrap();
                if effect.pos == pos && matches!(effect.event, 2019 | 2020) {
                    assert!(!effect.global);
                    return (effect.event, effect.data);
                }
            }
        }
    })
    .await
    .expect("missing progress effect")
}

#[tokio::test]
async fn mining_face_change_updates_both_clients_without_restarting_the_sound_clock() {
    let server = TestServer::start().await;
    let (mut a, _) = Client::enter(server.addr, "Digger").await;
    let (mut b, _) = Client::enter(server.addr, "Witness").await;
    let pos = BlockPos::new(3, -61, 0);
    let start = a.dig(action::START_DESTROY_BLOCK, 3, -61, 0).await;
    a.until_ack(start).await;
    let mut ticks = 0;
    let mut west = 0;
    while west < 6 {
        let mine = movement_effect(&mut a, pos).await;
        let other = movement_effect(&mut b, pos).await;
        ticks += 1;
        assert_eq!(mine, other);
        assert_eq!(mine.0, if ticks % 4 == 0 { 2020 } else { 2019 });
        if mine.1 == 4 {
            assert!(ticks > 2);
            west += 1;
        } else {
            assert_eq!((west, mine.1), (0, 1));
            assert!(ticks < 20, "did not update the face");
        }
        if ticks == 2 {
            let sequence = a.next_sequence();
            a.send(&play_in::PlayerAction {
                action: action::CHANGE_DESTROY_DIRECTION,
                pos,
                face: play::direction::WEST,
                sequence,
            })
            .await;
        }
    }
    let cancel = a.dig(action::ABORT_DESTROY_BLOCK, 3, -61, 0).await;
    a.until_ack(cancel).await;
    // A direction change by itself cannot start a dig. Barrier after a few
    // ticks also catches a listener that keeps sending after cancellation.
    let mut seq = a.dig(action::CHANGE_DESTROY_DIRECTION, 3, -61, 0).await;
    a.until_ack(seq).await;
    tokio::time::sleep(Duration::from_millis(275)).await;
    seq = a.dig(action::ABORT_DESTROY_BLOCK, 3, -61, 0).await;
    let events = a.until_ack(seq).await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Ev::Other(id) if *id == pb::LEVEL_EVENT))
    );
    server.stop().await;
}

async fn request(c: &mut Client, action: i32) {
    c.send(&play_in::ClientCommand { action }).await;
}

async fn immediate_respawn(c: &mut Client, set: Option<bool>) -> Option<bool> {
    if let Some(value) = set {
        c.send(&play_in::SetGameRule {
            entries: vec![(
                Identifier::parse("minecraft:immediate_respawn").unwrap(),
                value.to_string(),
            )],
        })
        .await;
    }
    request(c, play::client_command::REQUEST_GAMERULE_VALUES).await;
    request(c, play::client_command::REQUEST_STATS).await;
    let mut outcome = None;
    loop {
        let (id, data) = c.frame().await.unwrap();
        if id == pb::GAME_RULE_VALUES {
            let values = play_out::GameRuleValues::from_body(&data).unwrap().values;
            assert_eq!(values.len(), composter_world::gamerules::Rule::ALL.len());
            let (_, raw) = values
                .iter()
                .find(|(id, _)| id.as_str() == "minecraft:immediate_respawn")
                .unwrap();
            assert!(outcome.replace(raw.parse::<bool>().unwrap()).is_none());
        } else if id == pb::AWARD_STATS {
            let stats = play_out::AwardStats::from_body(&data).unwrap().stats;
            assert!(!stats.is_empty());
            return outcome;
        }
    }
}

#[tokio::test]
async fn rule_editor_requires_operator_and_stat_requests_do_not() {
    let server = TestServer::start().await;
    let (mut a, _) = Client::enter(server.addr, "Editor").await;
    let (mut b, _) = Client::enter(server.addr, "Visitor").await;
    assert!(server.core.console_command("op Editor".into()));
    a.wait_for(|e|matches!(e,Ev::Commands(tree) if tree.nodes.iter().any(|n|matches!(n,play_out::CommandNode::Literal{name,..} if name=="fill"))).then_some(())).await;
    assert_eq!(immediate_respawn(&mut a, None).await, Some(false));
    assert_eq!(immediate_respawn(&mut b, Some(true)).await, None);
    assert_eq!(immediate_respawn(&mut a, None).await, Some(false));
    assert_eq!(immediate_respawn(&mut a, Some(true)).await, Some(true));
    assert_eq!(immediate_respawn(&mut b, Some(false)).await, None);
    assert_eq!(immediate_respawn(&mut a, None).await, Some(true));
    server.stop().await;
}
