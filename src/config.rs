use std::time::Duration;

use serde::Deserialize;

#[derive(Deserialize, Debug)]
pub struct GesturesConfig {
    #[serde(default = "default_monitor")]
    pub monitor: String,
    pub gestures: Vec<GestureConfig>,
}

fn default_monitor() -> String {
    "eDP-1".to_string()
}

#[derive(Deserialize, Debug)]
pub struct GestureConfig {
    num_fingers: u32,
    kind: GestureKind,
    action: String,
    min_duration: Option<u64>,
    max_duration: Option<u64>,
    max_distance: Option<f64>,
    min_distance: Option<f64>,
    on_edge: Option<Vec<EdgeRequirement>>,
}

impl GestureConfig {
    pub fn run(&self) {
        std::process::Command::new("sh")
            .arg("-c")
            .arg(&self.action)
            .spawn()
            .expect("Failed to execute command");
    }

    pub fn should_trigger(
        &self,
        num_finger: u32,
        start_position: (f64, f64),
        current_position: (f64, f64),
        screen_size: (f64, f64),
        duration: Duration,
    ) -> bool {
        if num_finger != self.num_fingers {
            tracing::debug!("Gesture finger count mismatch, ignoring");
            return false;
        }

        if let Some(min_duration) = self.min_duration
            && duration < Duration::from_millis(min_duration)
        {
            tracing::debug!("Gesture duration below min_duration, ignoring");
            return false;
        }

        if let Some(max_duration) = self.max_duration
            && duration > Duration::from_millis(max_duration)
        {
            tracing::debug!("Gesture duration exceeds max_duration, ignoring");
            return false;
        }

        let dx = current_position.0 - start_position.0;
        let dy = current_position.1 - start_position.1;
        let distance = (dx * dx + dy * dy).sqrt();

        if let Some(min_distance) = self.min_distance
            && distance < min_distance
        {
            tracing::debug!("Gesture distance below min_distance, ignoring");
            return false;
        }

        if let Some(max_distance) = self.max_distance
            && distance > max_distance
        {
            tracing::debug!("Gesture distance exceeds max_distance, ignoring");
            return false;
        }

        if !self.is_on_screen_edge(
            start_position.0,
            start_position.1,
            screen_size.0,
            screen_size.1,
        ) {
            tracing::debug!("Gesture not on screen edge, ignoring");
            return false;
        }

        match self.kind {
            GestureKind::SwipeUp => {
                if is_vertical(dx, dy) && dy < 0.0 {
                    tracing::debug!("Gesture swipe up detected");
                    return true;
                }
            }
            GestureKind::SwipeDown => {
                if is_vertical(dx, dy) && dy > 0.0 {
                    tracing::debug!("Gesture swipe down detected");
                    return true;
                }
            }
            GestureKind::SwipeLeft => {
                if is_horizontal(dx, dy) && dx < 0.0 {
                    tracing::debug!("Gesture swipe left detected");
                    return true;
                }
            }
            GestureKind::SwipeRight => {
                if is_horizontal(dx, dy) && dx > 0.0 {
                    tracing::debug!("Gesture swipe right detected");
                    return true;
                }
            }
            GestureKind::Press => {
                // Press gesture does not depend on movement
                return true;
            }
        }

        false
    }

    fn is_on_screen_edge(&self, x: f64, y: f64, screen_width: f64, screen_height: f64) -> bool {
        let Some(on_edge) = &self.on_edge else {
            return true;
        };

        on_edge.iter().cloned().all(|r| {
            r.top.map(|size| y <= size as f64).unwrap_or(true)
                && r.left.map(|size| x <= size as f64).unwrap_or(true)
                && r.bottom
                    .map(|size| y >= (screen_height - size as f64))
                    .unwrap_or(true)
                && r.right
                    .map(|size| x >= (screen_width - size as f64))
                    .unwrap_or(true)
        })
    }
}

#[derive(Deserialize, Debug, Clone, Eq, PartialEq)]
pub struct EdgeRequirement {
    top: Option<u32>,
    left: Option<u32>,
    bottom: Option<u32>,
    right: Option<u32>,
}

#[derive(Deserialize, Debug)]
pub enum GestureKind {
    SwipeUp,
    SwipeDown,
    SwipeLeft,
    SwipeRight,
    Press,
}

impl GesturesConfig {
    pub fn from_path(path: impl AsRef<std::path::Path>) -> color_eyre::Result<Self> {
        let content = std::fs::read_to_string(path)?;
        let config: GesturesConfig = toml::from_str(&content)?;
        Ok(config)
    }
}

fn is_vertical(dx: f64, dy: f64) -> bool {
    dy.abs() > dx.abs()
}

fn is_horizontal(dx: f64, dy: f64) -> bool {
    dx.abs() > dy.abs()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn test_from_path() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("roland-config-{unique}.toml"));
        std::fs::write(
            &path,
            r#"
monitor = "eDP-1"

[[gestures]]
num_fingers = 2
kind = "SwipeDown"
action = "true"
min_distance = 100.0
"#,
        )
        .unwrap();

        let config = GesturesConfig::from_path(&path).unwrap();
        assert_eq!(config.monitor, "eDP-1");

        std::fs::remove_file(path).unwrap();
    }
}
