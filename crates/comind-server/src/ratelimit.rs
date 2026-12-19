//! In-memory fixed-window rate limiter. Sufficient for a single instance;
//! swap for a shared store (Redis, Postgres) when running several replicas.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::error::AppError;

#[derive(Default)]
pub struct RateLimiter {
    windows: Mutex<HashMap<String, (Instant, u32)>>,
}

impl RateLimiter {
    /// Counts one hit for `key`; errors once `limit` hits occurred within `window`.
    pub fn check(&self, key: &str, limit: u32, window: Duration) -> Result<(), AppError> {
        let now = Instant::now();
        let mut map = self.windows.lock().expect("rate limiter lock");
        if map.len() > 50_000 {
            map.retain(|_, (start, _)| now.duration_since(*start) < Duration::from_secs(3600));
        }
        let entry = map.entry(key.to_string()).or_insert((now, 0));
        if now.duration_since(entry.0) >= window {
            *entry = (now, 0);
        }
        if entry.1 >= limit {
            let retry = window
                .saturating_sub(now.duration_since(entry.0))
                .as_secs()
                .max(1);
            return Err(AppError::RateLimited {
                retry_after_secs: retry,
            });
        }
        entry.1 += 1;
        Ok(())
    }

    /// Like `check` but does not count a hit; used to block IPs after repeated auth failures.
    pub fn is_blocked(&self, key: &str, limit: u32, window: Duration) -> bool {
        let map = self.windows.lock().expect("rate limiter lock");
        map.get(key).is_some_and(|(start, count)| {
            Instant::now().duration_since(*start) < window && *count >= limit
        })
    }
}

pub const HOUR: Duration = Duration::from_secs(3600);
pub const QUARTER_HOUR: Duration = Duration::from_secs(900);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_after_limit_and_resets() {
        let rl = RateLimiter::default();
        let w = Duration::from_millis(50);
        assert!(rl.check("k", 2, w).is_ok());
        assert!(rl.check("k", 2, w).is_ok());
        assert!(matches!(
            rl.check("k", 2, w),
            Err(AppError::RateLimited { .. })
        ));
        assert!(rl.check("other", 2, w).is_ok());
        std::thread::sleep(Duration::from_millis(60));
        assert!(rl.check("k", 2, w).is_ok());
    }
}
