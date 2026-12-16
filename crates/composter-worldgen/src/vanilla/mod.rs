//! Vanilla Java Edition 26.3 world generation (bit-exact ports, data driven).
// The ports mirror Java's float/NaN semantics and control flow on purpose.
#![allow(
    clippy::neg_cmp_op_on_partial_ord,
    clippy::manual_clamp,
    clippy::explicit_counter_loop,
    clippy::type_complexity
)]

pub mod aquifer;
pub mod biome;
pub mod carver;
pub mod chunk;
pub mod data;
pub mod density;
pub mod feature;
pub mod generator;
pub mod noise;
pub mod provider;
pub mod random;
pub mod settings;
pub mod simplex;
pub mod structure;
pub mod surface;
