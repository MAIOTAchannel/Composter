//! `/particle`, `/ride` and `/spectate` (`ParticleCommand`, `RideCommand`, `SpectateCommand`).

use composter_world::BlockPos;

use super::selector::Ent;
use super::{CommandSource, Game, ViewUpdate};

const INCOMPLETE: &str = "Unknown or incomplete command, see below for error";

impl Game {
    /// The network id of a player or mob.
    pub(super) fn ent_network_id(&self, e: Ent) -> Option<i32> {
        match e {
            Ent::Player(u) => self.player_index(u).map(|i| self.players[i].entity_id),
            Ent::Mob(id) | Ent::Special(id) | Ent::Stand(id) => Some(id),
            Ent::Item(_) => None,
        }
    }

    pub(in crate::game) fn cmd_particle(&mut self, source: CommandSource, rest: &str) {
        match self.particle_command(source, rest) {
            Ok((text, count)) => {
                self.reply_success(source, text, true);
                self.finish(count, true);
            }
            Err(error) => self.fail(source, error),
        }
    }

    fn particle_command(&mut self, source: CommandSource, rest: &str) -> Result<(String, i32), String> {
        // `<name>[{options}] [<pos> <delta> <speed> <count> [force|normal] [<viewers>]]`: the
        // options keep their spaces.
        let mut words: Vec<&str> = Vec::new();
        let mut remaining = rest;
        loop {
            let (word, next) = super::nbt::split_arg(remaining);
            if word.is_empty() {
                break;
            }
            words.push(word);
            remaining = next;
        }
        let Some((first, tail)) = words.split_first() else {
            return Err(INCOMPLETE.into());
        };
        let (name, options) = match first.find('{') {
            Some(at) => (&first[..at], Some(&first[at..])),
            None => (*first, None),
        };
        let full = if name.contains(':') { name.to_owned() } else { format!("minecraft:{name}") };
        let particle = composter_data::particles::find(name)
            .ok_or_else(|| format!("Unknown particle: {full}"))?;
        let options = if super::particle_opts::takes_options(particle.name) {
            let compound = match options.map(super::nbt::parse_snbt).transpose() {
                Ok(Some(composter_nbt::Tag::Compound(c))) => Some(c),
                Ok(Some(_)) => return Err("Can't parse particle options: Expected object".into()),
                Ok(None) => None,
                Err(error) => return Err(format!("Can't parse particle options: {error}")),
            };
            super::particle_opts::encode(particle.name, compound.as_ref())
                .map_err(|error| format!("Can't parse particle options: {error}"))?
        } else {
            Vec::new()
        };
        let exec = self.ctx(source);
        let mut position = exec.pos;
        let mut delta = [0.0f32; 3];
        let (mut speed, mut count, mut force) = (0.0f32, 0, false);
        let mut viewers: Option<&str> = None;
        if !tail.is_empty() {
            position = self.exec_vec3(&exec, tail)?;
            if tail.len() > 3 {
                let d = self.exec_vec3(&exec, &tail[3..])?;
                delta = [d.x as f32, d.y as f32, d.z as f32];
                let [_, _, _, _, _, _, speed_word, count_word, mode @ ..] = tail else {
                    return Err(INCOMPLETE.into());
                };
                speed = speed_word
                    .parse()
                    .map_err(|_| format!("Expected float, found '{speed_word}'"))?;
                count = count_word
                    .parse()
                    .map_err(|_| format!("Expected integer, found '{count_word}'"))?;
                if let [mode, rest @ ..] = mode {
                    force = *mode == "force";
                    viewers = rest.first().copied();
                }
            }
        }
        let targets: Vec<usize> = match viewers {
            Some(text) => self
                .select(source, text, true)?
                .iter()
                .filter_map(|e| match e {
                    Ent::Player(u) => self.player_index(*u),
                    _ => None,
                })
                .collect(),
            None => (0..self.players.len()).collect(),
        };
        let limit: f64 = if force { 512.0 } else { 32.0 };
        let mut shown = 0;
        for i in targets {
            let p = &self.players[i];
            // Bedrock players get the particle too when it has a vanilla Bedrock effect (the frontend drops the rest).
            if p.closing || p.dim != exec.dim {
                continue;
            }
            let at = BlockPos::new(
                p.position.x.floor() as i32,
                p.position.y.floor() as i32,
                p.position.z.floor() as i32,
            );
            let (dx, dy, dz) = (
                f64::from(at.x) + 0.5 - position.x,
                f64::from(at.y) + 0.5 - position.y,
                f64::from(at.z) + 0.5 - position.z,
            );
            if dx * dx + dy * dy + dz * dz >= limit * limit {
                continue;
            }
            self.players[i].send(ViewUpdate::Particle {
                id: particle.id,
                name: particle.name,
                position,
                delta,
                speed,
                count,
                force,
                options: options.clone(),
            });
            shown += 1;
        }
        if shown == 0 {
            return Err("The particle was not visible for anybody".into());
        }
        Ok((format!("Displaying particle minecraft:{}", particle.name), shown))
    }

    pub(in crate::game) fn cmd_ride(&mut self, source: CommandSource, rest: &str) {
        match self.ride_command(source, rest) {
            Ok(text) => {
                self.reply_success(source, text, true);
                self.finish(1, true);
            }
            Err(error) => self.fail(source, error),
        }
    }

    fn ride_command(&mut self, source: CommandSource, rest: &str) -> Result<String, String> {
        let words: Vec<&str> = rest.split_whitespace().collect();
        let [target, verb, tail @ ..] = words.as_slice() else {
            return Err(INCOMPLETE.into());
        };
        let target = self.single_entity(source, target)?;
        let target_name = self.ent_label(target);
        let rider = self.ent_network_id(target);
        let current = rider.and_then(|id| self.rides.vehicle(id));
        if *verb == "dismount" {
            let Some(vehicle) = current else {
                return Err(format!("{target_name} is not riding any vehicle"));
            };
            let vehicle_name = self.vehicle_label(vehicle);
            self.dismount_entity(rider.unwrap_or_default());
            return Ok(format!("{target_name} stopped riding {vehicle_name}"));
        }
        let [vehicle] = tail else {
            return Err(INCOMPLETE.into());
        };
        let vehicle = self.single_entity(source, vehicle)?;
        if let Some(current) = current {
            return Err(format!(
                "{target_name} is already riding {}",
                self.vehicle_label(current)
            ));
        }
        if matches!(vehicle, Ent::Player(_)) {
            return Err("Players can't be ridden".into());
        }
        let vehicle_id = self.ent_network_id(vehicle);
        if let (Some(r), Some(v)) = (rider, vehicle_id)
            && (r == v || self.rides.rides_on(v, r))
        {
            return Err("Can't mount entity on itself or any of its passengers".into());
        }
        if self.ent_dim(target) != self.ent_dim(vehicle) {
            return Err("Can't mount entity in different dimension".into());
        }
        let vehicle_name = self.ent_label(vehicle);
        match (rider, vehicle_id) {
            (Some(r), Some(v)) if self.try_mount_entity(r, v, true) => {
                Ok(format!("{target_name} started riding {vehicle_name}"))
            }
            _ => Err(format!("{target_name} couldn't start riding {vehicle_name}")),
        }
    }

    fn vehicle_label(&self, id: i32) -> String {
        match self.players.iter().find(|p| p.entity_id == id) {
            Some(p) => p.profile.name.clone(),
            None => self.ent_label(Ent::Mob(id)),
        }
    }

    /// `EntityArgument.entity()`: exactly one entity.
    pub(in crate::game) fn single_entity(&mut self, source: CommandSource, text: &str) -> Result<Ent, String> {
        let found = self.select(source, text, false)?;
        match found.as_slice() {
            [one] => Ok(*one),
            [] => Err("No entity was found".into()),
            _ => Err("Only one entity is allowed, but the provided selector allows more than one".into()),
        }
    }

    pub(in crate::game) fn cmd_spectate(&mut self, source: CommandSource, rest: &str) {
        match self.spectate_command(source, rest) {
            Ok(text) => {
                self.reply_success(source, text, false);
                self.finish(1, true);
            }
            Err(error) => self.fail(source, error),
        }
    }

    fn spectate_command(&mut self, source: CommandSource, rest: &str) -> Result<String, String> {
        let words: Vec<&str> = rest.split_whitespace().collect();
        let target = match words.first() {
            Some(text) => Some(self.single_entity(source, text)?),
            None => None,
        };
        let viewer = match words.get(1) {
            Some(text) => match self.select(source, text, true)?.as_slice() {
                [Ent::Player(u)] => *u,
                _ => return Err("Only one player is allowed, but the provided selector allows more than one".into()),
            },
            None => match self.ctx(source).executor {
                Some(Ent::Player(u)) => u,
                _ => return Err("A player is required to run this command here".into()),
            },
        };
        let i = self.player_index(viewer).ok_or("No player was found")?;
        if target == Some(Ent::Player(viewer)) {
            return Err("Cannot spectate yourself".into());
        }
        if self.players[i].game_mode != crate::session::GameMode::Spectator {
            return Err(format!("{} is not in spectator mode", self.players[i].profile.name));
        }
        let camera = match target {
            Some(Ent::Item(id)) => Some(id),
            Some(e) => Some(
                self.ent_network_id(e)
                    .ok_or_else(|| format!("{} cannot be spectated", self.ent_label(e)))?,
            ),
            None => None,
        };
        // ServerPlayer.setCamera moves the viewer before the camera packet.
        // Re-selecting the same camera must not trigger another teleport.
        if self.players[i].camera != camera {
            if let Some(entity) = target {
                let pos = self.ent_pos(entity).ok_or("No entity was found")?;
                let rotation = self.players[i].rotation;
                if !self.teleport_evented(i, self.ent_dim(entity), pos, rotation, crate::extension::TeleportCause::Spectate) {
                    return Err(format!("{} cannot be spectated", self.ent_label(entity)));
                }
            }
            let i = self.player_index(viewer).ok_or("No player was found")?;
            self.players[i].camera = camera;
            self.players[i].send(ViewUpdate::Camera(camera));
        }
        Ok(match target {
            Some(e) => format!("Now spectating {}", self.ent_label(e)),
            None => "No longer spectating an entity".into(),
        })
    }
}
