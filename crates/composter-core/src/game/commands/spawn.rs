//! `/spawnpoint [targets] [pos] [angle]` (`SpawnPointCommand`): sets a forced respawn point
//! in the dimension the command runs in.

use composter_world::BlockPos;
use composter_world::persist::RespawnData;

use super::{CommandSource, Game, MAX_HORIZONTAL, MAX_VERTICAL, parse_block_coord, parse_coord};
use crate::extension::SpawnChangeCause;

impl Game {
    pub(in crate::game) fn cmd_spawnpoint(&mut self, source: CommandSource, rest: &str) {
        if let Err(message) = self.spawnpoint(source, rest) {
            self.reply(source, message);
        }
    }

    fn spawnpoint(&mut self, source: CommandSource, rest: &str) -> Result<(), String> {
        let args: Vec<&str> = rest.split_whitespace().collect();
        let (selector, coords): (&str, &[&str]) = match args.as_slice() {
            [] => ("@s", &[]),
            [selector] => (selector, &[]),
            [selector, coords @ ..] if coords.len() == 3 || coords.len() == 5 => (selector, coords),
            _ => return Err("Usage: /spawnpoint [targets] [x y z] [yaw pitch]".into()),
        };
        let targets = self.resolve_targets(source, selector)?;
        let base = self.source_position(source);
        let pos = match coords {
            [] => {
                let p = base.ok_or("Usage: /spawnpoint <targets> <x> <y> <z>")?;
                BlockPos::new(
                    p.x.floor() as i32,
                    p.y.floor() as i32,
                    p.z.floor() as i32,
                )
            }
            [xs, ys, zs, ..] => {
                let origin = base.map(|p| (p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32));
                let (hx, hy) = (MAX_HORIZONTAL as i32, MAX_VERTICAL as i32);
                BlockPos::new(
                    parse_block_coord(xs, origin.map(|b| b.0), hx)?,
                    parse_block_coord(ys, origin.map(|b| b.1), hy)?,
                    parse_block_coord(zs, origin.map(|b| b.2), hx)?,
                )
            }
            _ => unreachable!("one or three coordinates"),
        };
        let (yaw, pitch) = match coords {
            [_, _, _, yaw, pitch] => {
                let yaw = parse_coord(yaw, Some(0.0))? as f32;
                let pitch = parse_coord(pitch, Some(0.0))? as f32;
                ((yaw + 180.0).rem_euclid(360.0) - 180.0, pitch.clamp(-90.0, 90.0))
            }
            _ => (0.0, 0.0),
        };
        let dim = self.command_dim(source);
        let mut count = 0;
        let mut last = String::new();
        for uuid in targets {
            let Some(i) = self.player_index(uuid) else {
                continue;
            };
            let point = RespawnData {
                dimension: dim,
                pos,
                yaw,
                pitch,
                forced: true,
            };
            if self.change_respawn_point(i, Some(point), SpawnChangeCause::Command) {
                count += 1;
                last = self.players[i].profile.name.clone();
            }
        }
        if count == 0 {
            return Err("No player was found".into());
        }
        let who = if count == 1 {
            last
        } else {
            format!("{count} players")
        };
        self.reply_success(
            source,
            format!(
                "Set spawn point to {}, {}, {} [{yaw:?}, {pitch:?}] in {} for {who}",
                pos.x, pos.y, pos.z, dim.key()
            ),
            true,
        );
        self.finish(count, true);
        Ok(())
    }
}
