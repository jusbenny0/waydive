//! Platform-independent core: no I/O, everything unit tested.
//! Ported from the Python package `waydive` (geometry, safety, keys, action parsing).

pub mod action;
pub mod geometry;
pub mod keys;
pub mod pointer;
pub mod safety;
pub mod tree;
