//! Platform-independent core, everything unit tested.
//! Ported from the Python package `waydive` (geometry, safety, keys, action
//! parsing, tree filter, pointer loop, controller policy, audit log).

pub mod action;
pub mod audit;
pub mod controller;
pub mod find;
pub mod geometry;
pub mod keys;
pub mod pointer;
pub mod presence;
pub mod safety;
pub mod testing;
pub mod tree;
