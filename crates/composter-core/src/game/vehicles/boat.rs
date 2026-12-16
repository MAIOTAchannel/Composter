//! Boat motion: `AbstractBoat.tick`, `getStatus`, `floatBoat` and `controlBoat`.
//!
//! Pure over [`BoatWorld`]. On Java the rider's client moves the boat and the server validates
//! the reported position (`vehicles::java_move`); this simulation drives boats nobody rides, and
//! boats ridden from Bedrock, where the server is authoritative.

use composter_world::BlockPos;

pub const WIDTH: f64 = 1.375;
pub const HEIGHT: f64 = 0.5625;
const GRAVITY: f64 = 0.04;

/// `AbstractBoat.Status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::game) enum Status {
    InWater,
    UnderWater,
    UnderFlowingWater,
    OnLand,
    InAir,
}

/// What the boat physics asks of the world.
pub(in crate::game) trait BoatWorld {
    /// The water in the cell: absolute surface height and whether it flows (not a source).
    fn water_surface(&self, pos: BlockPos) -> Option<(f64, bool)>;
    /// `Block.getFriction` of the block (0.6 normally, 0.98 on ice); `None` for no solid block.
    fn friction_at(&self, pos: BlockPos) -> Option<f32>;
}

/// The rider's input of the tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BoatInput {
    pub left: bool,
    pub right: bool,
    pub up: bool,
    pub down: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::game) struct BoatBody {
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub yaw: f32,
    pub delta_rotation: f32,
    pub status: Status,
    pub old_status: Status,
    /// `waterLevel`: the surface height the boat floats on.
    pub water_level: f64,
    pub land_friction: f32,
    pub has_passenger: bool,
    pub has_player_rider: bool,
    pub paddle_left: bool,
    pub paddle_right: bool,
}

impl BoatBody {
    pub fn new(pos: [f64; 3], yaw: f32) -> BoatBody {
        BoatBody {
            pos,
            vel: [0.0; 3],
            yaw,
            delta_rotation: 0.0,
            status: Status::InAir,
            old_status: Status::InAir,
            water_level: 0.0,
            land_friction: 0.0,
            has_passenger: false,
            has_player_rider: false,
            paddle_left: false,
            paddle_right: false,
        }
    }

    fn bounds(&self) -> ([f64; 3], [f64; 3]) {
        let h = WIDTH / 2.0;
        (
            [self.pos[0] - h, self.pos[1], self.pos[2] - h],
            [self.pos[0] + h, self.pos[1] + HEIGHT, self.pos[2] + h],
        )
    }
}

fn cells(min: [f64; 3], max: [f64; 3]) -> impl Iterator<Item = BlockPos> {
    let (x0, x1) = (min[0].floor() as i32, max[0].ceil() as i32);
    let (y0, y1) = (min[1].floor() as i32, max[1].ceil() as i32);
    let (z0, z1) = (min[2].floor() as i32, max[2].ceil() as i32);
    (x0..x1).flat_map(move |x| (y0..y1).flat_map(move |y| (z0..z1).map(move |z| BlockPos::new(x, y, z))))
}

/// `AbstractBoat.getStatus`.
pub(in crate::game) fn status(world: &dyn BoatWorld, body: &mut BoatBody) -> Status {
    let (min, max) = body.bounds();
    // isUnderwater: water over the whole top of the box.
    let top = max[1];
    let mut under = false;
    let mut flowing = false;
    let mut all_wet = true;
    for pos in cells(
        [min[0], top - 0.001, min[2]],
        [max[0], top + 0.0, max[2]],
    ) {
        match world.water_surface(pos) {
            Some((surface, flows)) if top < surface => {
                under = true;
                flowing |= flows;
            }
            _ => all_wet = false,
        }
    }
    if under && all_wet {
        return if flowing {
            Status::UnderFlowingWater
        } else {
            Status::UnderWater
        };
    }
    // checkInWater
    let mut in_water = false;
    body.water_level = f64::MIN;
    for pos in cells(
        [min[0], min[1], min[2]],
        [max[0], min[1] + 0.001, max[2]],
    ) {
        if let Some((surface, _)) = world.water_surface(pos)
            && min[1] < surface
        {
            body.water_level = body.water_level.max(surface);
            in_water = true;
        }
    }
    if in_water {
        return Status::InWater;
    }
    // getGroundFriction: the average over the cells just below the box.
    let mut sum = 0.0_f32;
    let mut count = 0u32;
    for pos in cells(
        [min[0], min[1] - 0.001, min[2]],
        [max[0], min[1], max[2]],
    ) {
        if let Some(f) = world.friction_at(pos) {
            sum += f;
            count += 1;
        }
    }
    if count > 0 {
        body.land_friction = sum / count as f32;
        Status::OnLand
    } else {
        Status::InAir
    }
}

/// `AbstractBoat.floatBoat`.
fn float_boat(body: &mut BoatBody) {
    let mut gravity = -GRAVITY;
    let mut lift = 0.0;
    let inv_friction: f64;
    if body.old_status == Status::InAir
        && body.status != Status::InAir
        && body.status != Status::OnLand
    {
        body.pos[1] = body.water_level.max(body.pos[1]) - HEIGHT + 0.101;
        body.vel[1] = 0.0;
        body.status = Status::InWater;
    } else {
        match body.status {
            Status::InWater => {
                lift = (body.water_level - body.pos[1]) / HEIGHT;
                inv_friction = 0.9;
            }
            Status::UnderFlowingWater => {
                gravity = -7.0e-4;
                inv_friction = 0.9;
            }
            Status::UnderWater => {
                lift = 0.01;
                inv_friction = 0.45;
            }
            Status::InAir => inv_friction = 0.9,
            Status::OnLand => {
                inv_friction = f64::from(body.land_friction);
                if body.has_player_rider {
                    body.land_friction /= 2.0;
                }
            }
        }
        body.vel[0] *= inv_friction;
        body.vel[1] += gravity;
        body.vel[2] *= inv_friction;
        body.delta_rotation *= inv_friction as f32;
        if lift > 0.0 {
            body.vel[1] = (body.vel[1] + lift * (GRAVITY / 0.65)) * 0.75;
        }
    }
}

/// `AbstractBoat.controlBoat`.
pub(in crate::game) fn control(body: &mut BoatBody, input: BoatInput) {
    if !body.has_passenger {
        return;
    }
    let mut accel = 0.0_f32;
    if input.left {
        body.delta_rotation -= 1.0;
    }
    if input.right {
        body.delta_rotation += 1.0;
    }
    if input.right != input.left && !input.up && !input.down {
        accel += 0.005;
    }
    body.yaw += body.delta_rotation;
    if input.up {
        accel += 0.04;
    }
    if input.down {
        accel -= 0.005;
    }
    let yaw = f64::from(body.yaw).to_radians();
    body.vel[0] += -yaw.sin() * f64::from(accel);
    body.vel[2] += yaw.cos() * f64::from(accel);
    body.paddle_left = (input.right && !input.left) || input.up;
    body.paddle_right = (input.left && !input.right) || input.up;
}

/// One tick of the boat on its own: status, float, optional rider input, then the move.
pub(in crate::game) fn tick(world: &dyn BoatWorld, body: &mut BoatBody, input: Option<BoatInput>) {
    body.old_status = body.status;
    body.status = status(world, body);
    float_boat(body);
    if let Some(input) = input {
        control(body, input);
    }
    let v = body.vel;
    body.pos = [body.pos[0] + v[0], body.pos[1] + v[1], body.pos[2] + v[2]];
    // The hull rests on whatever is below it: nothing solid is entered vertically.
    let min = body.pos[1];
    let h = WIDTH / 2.0;
    let mut floor = f64::MIN;
    for pos in cells(
        [body.pos[0] - h, min - 1.0, body.pos[2] - h],
        [body.pos[0] + h, min, body.pos[2] + h],
    ) {
        if world.friction_at(pos).is_some() {
            floor = floor.max(f64::from(pos.y) + 1.0);
        }
    }
    if body.pos[1] < floor {
        body.pos[1] = floor;
        body.vel[1] = 0.0;
    }
}

/// `Boat` passenger offsets (`getPassengerAttachmentPoint` with two seats): the first rider
/// sits forward, the second back, in the boat's local frame (z forward).
pub fn seat_offset(index: usize, passengers: usize) -> [f64; 3] {
    let along = match (passengers > 1, index) {
        (true, 0) => 0.2,
        (true, _) => -0.6,
        (false, _) => 0.0,
    };
    [0.0, 0.0625, along]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Water fills `y < surface` over the whole plane; ground below `ground`.
    struct Lake {
        surface: Option<f64>,
        ground: i32,
        friction: f32,
    }

    impl BoatWorld for Lake {
        fn water_surface(&self, pos: BlockPos) -> Option<(f64, bool)> {
            let s = self.surface?;
            (pos.y > self.ground && f64::from(pos.y) < s).then(|| (f64::from(pos.y) + 1.0, false))
        }
        fn friction_at(&self, pos: BlockPos) -> Option<f32> {
            (pos.y <= self.ground).then_some(self.friction)
        }
    }

    #[test]
    fn a_boat_in_the_air_falls_onto_the_ground_and_stops() {
        let world = Lake {
            surface: None,
            ground: 63,
            friction: 0.6,
        };
        let mut boat = BoatBody::new([0.5, 70.0, 0.5], 0.0);
        for _ in 0..100 {
            tick(&world, &mut boat, None);
        }
        assert!((boat.pos[1] - 64.0).abs() < 1.0e-9, "rests on the ground: {:?}", boat.pos);
        assert_eq!(boat.status, Status::OnLand);
    }

    #[test]
    fn a_boat_dropped_into_water_floats_at_the_surface() {
        let world = Lake {
            surface: Some(65.0),
            ground: 60,
            friction: 0.6,
        };
        let mut boat = BoatBody::new([0.5, 64.65, 0.5], 0.0);
        for _ in 0..200 {
            tick(&world, &mut boat, None);
        }
        // Floats with the hull submerged a little below the surface.
        assert!(boat.pos[1] > 64.0 && boat.pos[1] < 65.0, "{:?}", boat.pos);
        assert!(boat.vel[1].abs() < 0.01, "settled: {:?}", boat.vel);
    }

    #[test]
    fn a_rider_pressing_forward_accelerates_the_boat_along_its_heading() {
        let world = Lake {
            surface: Some(65.0),
            ground: 60,
            friction: 0.6,
        };
        let mut boat = BoatBody::new([0.5, 64.65, 0.5], 0.0);
        boat.has_passenger = true;
        for _ in 0..40 {
            tick(
                &world,
                &mut boat,
                Some(BoatInput {
                    up: true,
                    ..Default::default()
                }),
            );
        }
        assert!(boat.pos[2] > 2.0, "yaw 0 heads along +z: {:?}", boat.pos);
        assert!((boat.pos[0] - 0.5).abs() < 1.0e-6);
        assert!(boat.paddle_left && boat.paddle_right);
    }

    #[test]
    fn ice_keeps_the_speed_where_plain_ground_kills_it() {
        let run = |friction: f32| {
            let world = Lake {
                surface: None,
                ground: 63,
                friction,
            };
            let mut boat = BoatBody::new([0.5, 64.0, 0.5], 0.0);
            boat.vel = [0.0, 0.0, 0.5];
            boat.status = Status::OnLand;
            boat.old_status = Status::OnLand;
            for _ in 0..10 {
                tick(&world, &mut boat, None);
            }
            boat.pos[2]
        };
        assert!(run(0.98) > run(0.6) * 3.0, "ice {} vs ground {}", run(0.98), run(0.6));
    }

    #[test]
    fn two_riders_sit_front_and_back() {
        let front = seat_offset(0, 2);
        let back = seat_offset(1, 2);
        assert!(front[2] > back[2]);
        assert_eq!(seat_offset(0, 1)[2], 0.0);
    }
}
