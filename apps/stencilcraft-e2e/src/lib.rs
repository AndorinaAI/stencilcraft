//! The end-to-end gate: the real StencilCraft window on a headless Weston, driven through the app's
//! `--control` port like a user would drive it (pointer events in window points), with the
//! `.feature` files of `apps/stencilcraft/specs/weston` as the scenarios.
//!
//! Panels and backend rules stay with `egui_kittest` and `cargo test`; this crate is for what only a
//! real window shows: that a control can be reached and used with a pointer. See
//! `docs/adr/0004-weston-end-to-end-gate.md`.

pub mod gherkin;
pub mod session;
pub mod steps;
