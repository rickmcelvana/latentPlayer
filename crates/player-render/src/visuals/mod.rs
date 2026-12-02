//! The visuals themselves -- one module per entry in
//! [`VisualKind`](crate::VisualKind).
//!
//! Everything in here implements [`Visual`](crate::Visual) and nothing in here
//! knows which shell it is running in, how big the window is, whether it is
//! fullscreen, or that a gallery exists at all. That is the host's half of the
//! seam (see `crate::visual`), and the reason a new visual is a file here plus
//! one line of registry rather than a change to either shell.

mod aurora;
mod bars;
mod deep_sea;
mod history;
mod kaleidoscope;
mod march;
mod milkdrop;
mod moonlit_ocean;
mod night_drive;
mod palette;
mod particles;
mod rainy_window;
mod scale;
mod solid;
mod starfield;
mod tunnel;
mod vectorscope;
mod waterfall;

pub use aurora::Aurora;
pub use bars::SpectrumBars;
pub use deep_sea::DeepSea;
pub use kaleidoscope::Kaleidoscope;
pub use milkdrop::MilkDropVisual;
pub use moonlit_ocean::MoonlitOcean;
pub use night_drive::NightDrive;
pub use particles::ParticleField;
pub use rainy_window::RainyWindow;
pub use solid::RaymarchedSolid;
pub use starfield::StarfieldWarp;
pub use tunnel::{OscilloscopeTunnel, TUNNEL_SECONDS};
pub use vectorscope::Vectorscope;
pub use waterfall::{SpectrogramWaterfall, HISTORY_SECONDS};
