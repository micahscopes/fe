//! Deprecated GPU code generator. See the crate README for the Sonatina migration.

mod bounds;
pub mod dispatch;
pub mod dump;
pub mod exchange;
pub mod gir;
pub mod interp;
pub mod lower;
pub mod simplify;
pub mod structure;
pub mod wgsl;

#[cfg(test)]
mod tests;
