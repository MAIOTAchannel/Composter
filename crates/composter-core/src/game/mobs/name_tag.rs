//! `NameTagItem.interactLivingEntity`: a name tag with a custom name (the `custom_name` component, set in an anvil)
//! names the living entity it is used on. Players cannot be named (`EntityType.canSerialize`); the name is set with
//! `Entity.setCustomName` (saved as `CustomName` and synced as `DATA_CUSTOM_NAME`), a `Mob` also stays for good
//! (`setPersistenceRequired`) and one tag is used up unless the player is in creative mode. `Mob.interact` tries
//! the tag before anything else the mob does with the held item, and a non-marker armor stand takes it too
//! (`ArmorStand.interactAt` passes for a name tag). A vindicator called "Johnny" turns hostile to every mob
//! (`Vindicator.setCustomName`, saved as `Johnny`). "Dinnerbone", "Grumm", "jeb_" and "Toast" are drawn by the
//! client from the synced name alone.

use composter_data::items;
use composter_nbt::Tag;

use super::super::Game;
use super::super::combat::within_box_range;
use super::super::mining::eye_height;
use crate::session::{GameMode, Hand, Position};

impl super::Mob {
    /// `Mob.setCustomName`; a vindicator named "Johnny" stays Johnny (`Vindicator.setCustomName`).
    pub(in crate::game) fn apply_custom_name(&mut self, name: Option<Tag>) {
        let johnny = self.name == "minecraft:vindicator"
            && name.as_ref().is_some_and(|n| crate::session::custom_name_text(n) == "Johnny");
        self.common.set_custom_name(name);
        if johnny {
            self.set_flag("Johnny", true);
        }
    }
}

impl Game {
    /// The custom name a held stack would give (`None` when it is not a name tag with a name): the stack's
    /// `custom_name` component as it was read, so a styled name keeps its style on the entity.
    fn name_tag_name(&self, i: usize, hand: Hand) -> Option<Tag> {
        let stack = self.players[i].inventory[self.hand_slot(i, hand)].as_ref()?;
        if items::name(stack.item) != Some("minecraft:name_tag") {
            return None;
        }
        let meta = stack.meta.as_ref()?;
        meta.custom_name.as_ref().filter(|n| !n.is_empty())?;
        meta.custom_name_tag()
    }

    /// Uses the name tag in `hand` on the mob or armor stand `target`. True when the click was spent.
    pub(in crate::game) fn use_name_tag(&mut self, i: usize, target: i32, hand: Hand) -> bool {
        let Some(name) = self.name_tag_name(i, hand) else {
            return false;
        };
        let p = &self.players[i];
        let eye = Position { y: p.position.y + eye_height(p.sneaking), ..p.position };
        let reach = if p.game_mode == GameMode::Creative { 8.0 } else { 6.0 };
        if let Some(m) = self.mobs.get(&target) {
            if m.health <= 0.0 || m.remove_at.is_some() || !within_box_range(eye, m.bbox(), reach) {
                return false;
            }
            let m = self.mobs.get_mut(&target).unwrap();
            m.apply_custom_name(Some(name));
            m.persistence_required = true;
        } else if let Some(h) = self.hangings.get(&target)
            && h.stand().is_some_and(|s| s.health > 0.0)
        {
            if !within_box_range(eye, h.bbox(), reach) {
                return false;
            }
            self.hangings.get_mut(&target).unwrap().common.set_custom_name(Some(name));
        } else {
            return false;
        }
        self.consume_hand_item(i, hand);
        true
    }
}
