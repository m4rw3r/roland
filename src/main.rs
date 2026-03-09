use clap::Parser;
use input::event::TouchEvent;
use input::event::touch::{TouchEventPosition, TouchEventSlot};
use input::{Event as InputEvent, Libinput, LibinputInterface};
use rustix::event::{PollFd, PollFlags, poll};
use std::fs::{File, OpenOptions};
use std::os::unix::{
    fs::OpenOptionsExt,
    io::{AsFd, OwnedFd},
};
use std::path::{Path, PathBuf};
use std::process::Command;

extern crate libc;
use libc::{O_RDONLY, O_RDWR, O_WRONLY};

use crate::gesture::GestureState;

mod config;
mod gesture;

/// Touch Gesture Daemon
#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
struct Args {
    /// Size of screen edge zone in pixels
    #[arg(long, short)]
    config: PathBuf,
}

struct Interface;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OutputTransform {
    Normal,
    Rot90,
    Rot180,
    Rot270,
}

impl OutputTransform {
    fn from_niri(value: &str) -> Self {
        match value {
            "Normal" | "normal" => Self::Normal,
            "90" => Self::Rot90,
            "180" => Self::Rot180,
            "270" => Self::Rot270,
            other => {
                tracing::warn!(
                    transform = other,
                    "Unsupported niri output transform, using normal"
                );
                Self::Normal
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct DisplayState {
    width: u32,
    height: u32,
    transform: OutputTransform,
}

impl DisplayState {
    fn physical_dimensions(self) -> (u32, u32) {
        match self.transform {
            OutputTransform::Normal | OutputTransform::Rot180 => (self.width, self.height),
            OutputTransform::Rot90 | OutputTransform::Rot270 => (self.height, self.width),
        }
    }

    fn remap_point(self, raw_x: f64, raw_y: f64) -> (f64, f64) {
        let width = self.width as f64;
        let height = self.height as f64;

        let (x, y) = match self.transform {
            OutputTransform::Normal => (raw_x, raw_y),
            OutputTransform::Rot90 => (width - raw_y, raw_x),
            OutputTransform::Rot180 => (width - raw_x, height - raw_y),
            OutputTransform::Rot270 => (raw_y, height - raw_x),
        };

        (x.clamp(0.0, width), y.clamp(0.0, height))
    }
}

impl LibinputInterface for Interface {
    fn open_restricted(&mut self, path: &Path, flags: i32) -> Result<OwnedFd, i32> {
        OpenOptions::new()
            .custom_flags(flags)
            .read((flags & O_RDONLY != 0) | (flags & O_RDWR != 0))
            .write((flags & O_WRONLY != 0) | (flags & O_RDWR != 0))
            .open(path)
            .map(|file| file.into())
            .map_err(|err| err.raw_os_error().unwrap())
    }

    fn close_restricted(&mut self, fd: OwnedFd) {
        let _ = File::from(fd);
    }
}

fn main() {
    let args = Args::parse();
    tracing_subscriber::fmt::init();

    let config = config::GesturesConfig::from_path(&args.config).unwrap();
    let monitor = config.monitor.clone();

    let mut input = Libinput::new_with_udev(Interface);
    input
        .udev_assign_seat("seat0")
        .expect("Failed to obtain seat");
    let mut cached_display_state =
        get_output_state(Some(&monitor)).expect("Failed to obtain output state");
    let mut active_display_state = None;

    tracing::debug!(?cached_display_state, "Starting with display state");

    let mut state = GestureState::new(
        config,
        cached_display_state.width as f64,
        cached_display_state.height as f64,
    );

    loop {
        // Wait for events using poll() to avoid busy-waiting
        let poll_fd = PollFd::from_borrowed_fd(input.as_fd(), PollFlags::IN);
        poll(&mut [poll_fd], -1).unwrap();

        // Process events when available
        input.dispatch().unwrap();
        for event in &mut input {
            tracing::debug!("Got event {:?}", event);

            match event {
                InputEvent::Touch(TouchEvent::Motion(touch_event)) => {
                    let display_state = active_display_state.unwrap_or(cached_display_state);
                    let (x, y) = get_touch_position(&touch_event, display_state);
                    state.update(touch_event.seat_slot(), x, y);
                }
                InputEvent::Touch(TouchEvent::Down(touch_event)) => {
                    if let Some(display_state) = get_output_state(Some(&monitor)) {
                        cached_display_state = display_state;
                    } else {
                        tracing::warn!(
                            "Failed to refresh output state, using cached display state"
                        );
                    }

                    active_display_state = Some(cached_display_state);
                    state.set_screen_dimensions(
                        cached_display_state.width as f64,
                        cached_display_state.height as f64,
                    );

                    let (x, y) = get_touch_position(&touch_event, cached_display_state);
                    state.handle_touch_down(touch_event.seat_slot(), x, y);
                }
                InputEvent::Touch(TouchEvent::Up(touch_event)) => {
                    state.handle_touch_up(touch_event.seat_slot());
                    if state.is_idle() {
                        active_display_state = None;
                    }
                }
                _ => {}
            }
        }
    }
}

fn get_touch_position<T: TouchEventPosition>(
    touch_event: &T,
    display_state: DisplayState,
) -> (f64, f64) {
    let (physical_width, physical_height) = display_state.physical_dimensions();
    let raw_x = touch_event.x_transformed(physical_width);
    let raw_y = touch_event.y_transformed(physical_height);

    display_state.remap_point(raw_x, raw_y)
}

fn get_output_state(monitor: Option<&str>) -> Option<DisplayState> {
    #[derive(serde::Deserialize)]
    struct OutputData {
        logical: Option<LogicalDimensions>,
    }

    #[derive(serde::Deserialize)]
    struct LogicalDimensions {
        width: u32,
        height: u32,
        transform: String,
    }

    let output = Command::new("niri")
        .arg("msg")
        .arg("-j")
        .arg("outputs")
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let json_str = String::from_utf8(output.stdout).ok()?;
    let outputs: std::collections::HashMap<String, OutputData> =
        serde_json::from_str(&json_str).ok()?;

    let output = match monitor {
        Some(name) => outputs.get(name),
        None => outputs.values().next(),
    }?;

    output.logical.as_ref().map(|logical| DisplayState {
        width: logical.width,
        height: logical.height,
        transform: OutputTransform::from_niri(&logical.transform),
    })
}

#[cfg(test)]
mod tests {
    use super::{DisplayState, OutputTransform};

    #[test]
    fn remap_point_for_90_degree_rotation() {
        let state = DisplayState {
            width: 600,
            height: 1000,
            transform: OutputTransform::Rot90,
        };

        assert_eq!(state.physical_dimensions(), (1000, 600));
        assert_eq!(state.remap_point(100.0, 200.0), (400.0, 100.0));
    }

    #[test]
    fn remap_point_for_180_degree_rotation() {
        let state = DisplayState {
            width: 1000,
            height: 600,
            transform: OutputTransform::Rot180,
        };

        assert_eq!(state.remap_point(100.0, 200.0), (900.0, 400.0));
    }

    #[test]
    fn remap_point_for_270_degree_rotation() {
        let state = DisplayState {
            width: 600,
            height: 1000,
            transform: OutputTransform::Rot270,
        };

        assert_eq!(state.physical_dimensions(), (1000, 600));
        assert_eq!(state.remap_point(100.0, 200.0), (200.0, 900.0));
    }
}
