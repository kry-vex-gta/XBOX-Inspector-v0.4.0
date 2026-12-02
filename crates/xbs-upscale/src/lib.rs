//! Upscaler and frame-generation planning that needs no library.
//!
//! Ported from `VIctory-NVIDIA-main`: `crates/victory-gpu/src/streamline/plan.rs`
//! (DLSS modes, render sizes, FidelityFX states, camera constants) and
//! `crates/victory-gpu/src/streamline/fg_rect.rs` (the frame-generation
//! rectangle and its letterbox detection). `pace` is the frame-rate model of
//! `crates/victory-loader/src/frame_rate.rs`: the arithmetic the title uses to
//! turn a rate into a frame time and a present interval.
//!
//! What is deliberately *not* here: the title's byte patches. `frame_rate.rs`
//! rewrites `game_scarlett_master.exe` at fixed image offsets; this port keeps
//! only the read-only arithmetic and never writes into a game image.

pub mod band;
pub mod mode;
pub mod pace;
