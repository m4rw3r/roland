use std::collections::HashMap;
use std::time::Instant;

use crate::config::GesturesConfig;

#[derive(Debug)]
pub struct GestureState {
    touches: HashMap<u32, (f64, f64)>,
    swipe: Option<Gesture>,
    config: GesturesConfig,
    screen_dimensions: (f64, f64),
}

impl GestureState {
    pub fn new(config: GesturesConfig, screen_width: f64, screen_height: f64) -> Self {
        Self {
            touches: HashMap::new(),
            swipe: None,
            config,
            screen_dimensions: (screen_width, screen_height),
        }
    }

    pub fn set_screen_dimensions(&mut self, screen_width: f64, screen_height: f64) {
        self.screen_dimensions = (screen_width, screen_height);
    }

    pub fn is_idle(&self) -> bool {
        self.touches.is_empty()
    }
}

#[derive(Debug)]
struct Gesture {
    start_position: (f64, f64),
    start_time: Instant,
    triggered: bool,
}

impl Gesture {
    fn new(start_position: (f64, f64)) -> Self {
        tracing::debug!("New gesture with position {start_position:?}");
        Self {
            start_position,
            start_time: Instant::now(),
            triggered: false,
        }
    }
}

impl GestureState {
    fn active_touches(&self) -> u32 {
        self.touches.len() as u32
    }

    fn current_position(&self) -> Option<(f64, f64)> {
        if self.touches.is_empty() {
            return None;
        }

        let (sum_x, sum_y) = self
            .touches
            .values()
            .fold((0.0, 0.0), |(sum_x, sum_y), (x, y)| (sum_x + x, sum_y + y));
        let count = self.touches.len() as f64;

        Some((sum_x / count, sum_y / count))
    }

    fn reset_swipe(&mut self) {
        self.swipe = self.current_position().map(Gesture::new);
    }

    fn matching_gesture_index(
        &self,
        start_position: (f64, f64),
        current_position: (f64, f64),
        duration: std::time::Duration,
    ) -> Option<usize> {
        let active_touches = self.active_touches();

        self.config.gestures.iter().position(|gesture_config| {
            gesture_config.should_trigger(
                active_touches,
                start_position,
                current_position,
                self.screen_dimensions,
                duration,
            )
        })
    }

    fn trigger_matching_gesture(&mut self) {
        let Some(swipe) = self.swipe.as_ref() else {
            return;
        };
        if swipe.triggered {
            return;
        }

        let Some(current_position) = self.current_position() else {
            return;
        };

        let duration = swipe.start_time.elapsed();
        let Some(gesture_index) =
            self.matching_gesture_index(swipe.start_position, current_position, duration)
        else {
            return;
        };

        let gesture = &self.config.gestures[gesture_index];
        tracing::info!(?gesture, "Triggering gesture");
        gesture.run();

        if let Some(swipe) = &mut self.swipe {
            swipe.triggered = true;
        }
    }

    pub fn update(&mut self, slot: u32, x: f64, y: f64) {
        tracing::trace!(slot, "Updating position to ({}, {})", x, y);
        self.touches.insert(slot, (x, y));
        self.check_press_gestures();
    }

    fn check_press_gestures(&mut self) {
        self.trigger_matching_gesture();
    }

    pub fn handle_touch_down(&mut self, slot: u32, x: f64, y: f64) {
        tracing::debug!(slot, position = ?(x, y), "Touch down");
        self.touches.insert(slot, (x, y));
        tracing::trace!("Active touches incremented {}", self.active_touches());

        if self.swipe.as_ref().is_none_or(|gesture| !gesture.triggered) {
            self.reset_swipe();
        }
    }

    pub fn handle_touch_up(&mut self, slot: u32) {
        tracing::debug!(slot, "Touch up");
        self.trigger_matching_gesture();

        self.touches.remove(&slot);
        tracing::trace!("Active touches decremented {}", self.active_touches());

        if self.touches.is_empty() {
            self.swipe = None;
        } else if self
            .swipe
            .as_ref()
            .is_some_and(|gesture| !gesture.triggered)
        {
            self.reset_swipe();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_config() -> GesturesConfig {
        toml::from_str(
            r#"
monitor = "eDP-1"

[[gestures]]
num_fingers = 2
kind = "SwipeRight"
action = "true"
min_distance = 100.0

[[gestures]]
num_fingers = 2
kind = "SwipeDown"
action = "true"
min_distance = 100.0
"#,
        )
        .unwrap()
    }

    #[test]
    fn two_finger_swipe_uses_centroid_instead_of_mixed_slots() {
        let mut state = GestureState::new(test_config(), 1000.0, 1000.0);

        state.handle_touch_down(10, 100.0, 10.0);
        state.handle_touch_down(11, 300.0, 10.0);
        state.update(10, 100.0, 180.0);
        state.update(11, 300.0, 180.0);

        assert_eq!(state.current_position(), Some((200.0, 180.0)));
        assert_eq!(
            state.swipe.as_ref().map(|swipe| swipe.start_position),
            Some((200.0, 10.0))
        );

        let swipe = state.swipe.as_ref().unwrap();
        assert_eq!(
            state.matching_gesture_index(
                swipe.start_position,
                state.current_position().unwrap(),
                swipe.start_time.elapsed(),
            ),
            Some(1)
        );
    }

    #[test]
    fn lifting_one_finger_keeps_remaining_touches_active() {
        let mut state = GestureState::new(test_config(), 1000.0, 1000.0);

        state.handle_touch_down(10, 100.0, 10.0);
        state.handle_touch_down(11, 300.0, 10.0);
        state.handle_touch_up(10);

        assert_eq!(state.active_touches(), 1);
        assert!(state.swipe.is_some());
    }
}
