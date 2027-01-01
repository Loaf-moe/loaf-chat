//! The tests of Loaf's GPUI fork (`vendor/`): each patched text system,
//! given the fonts the desktop app embeds, its video frames, its
//! animated images, the glyphs a test window paints and gpui-base's
//! spoilers and mentions, through the public API.

extern crate alloc;

#[cfg(test)]
#[cfg(target_os = "macos")]
mod apple;
#[cfg(test)]
mod cosmic;
#[cfg(test)]
mod glyphs;
#[cfg(test)]
mod img;
#[cfg(test)]
mod mention;
#[cfg(test)]
mod name;
#[cfg(test)]
mod spoiler;
#[cfg(test)]
mod support;
#[cfg(test)]
mod video;
#[cfg(test)]
#[cfg(target_os = "linux")]
mod video_gpu;
#[cfg(test)]
#[cfg(target_os = "macos")]
mod video_render;
