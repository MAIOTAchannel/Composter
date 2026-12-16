use super::*;
use crate::loot::SplitMix64;

#[test]
fn a_chest_table_rolls_known_items() {
    let ctx = JsonContext::default();
    let mut seen = 0;
    for seed in 0..20 {
        let stacks = roll("chests/simple_dungeon", &ctx, &mut SplitMix64(seed)).unwrap();
        assert!(!stacks.is_empty());
        for (name, count) in stacks {
            assert!(crate::items::id(&name).is_some(), "{name}");
            assert!(count > 0);
            seen += 1;
        }
    }
    assert!(seen > 20);
    assert!(roll("nope/nothing", &ctx, &mut SplitMix64(1)).is_none());
}

#[test]
fn a_zombie_drops_rotten_flesh_up_to_two() {
    let ctx = JsonContext::default();
    let mut most = 0;
    for seed in 0..50 {
        for (name, count) in roll("entities/zombie", &ctx, &mut SplitMix64(seed)).unwrap() {
            if name == "minecraft:rotten_flesh" {
                most = most.max(count);
            }
        }
    }
    assert_eq!(most, 2);
}
