//! Plugins' timers (WIT `registry.set-timer`).
//!
//! Plugins only run when the host calls them, so a plugin that wants to look
//! again later (git checking for commits made in a terminal, say, or waiting
//! for a pause in typing) sets a timer. The window wakes when the earliest
//! is due (`App` sleeps until [`Timers::next`]), and the session sends each
//! one that's due to its plugin as a `timer` event.

use std::time::{Duration, Instant};

/// Shortest wait, so a plugin can't keep the editor busy with timers.
const MIN_WAIT: Duration = Duration::from_millis(50);
const MAX_PER_PLUGIN: usize = 32;

#[derive(Default)]
pub struct Timers {
    /// (plugin, name, when it's due).
    waiting: Vec<(usize, String, Instant)>,
}

impl Timers {
    /// Set `owner`'s timer `name` to go off after `wait`, starting it again
    /// if it's already waiting.
    pub fn set(&mut self, owner: usize, name: String, wait: Duration) {
        self.cancel(owner, &name);
        if self.waiting.iter().filter(|(o, _, _)| *o == owner).count() >= MAX_PER_PLUGIN {
            return;
        }
        self.waiting.push((owner, name, Instant::now() + wait.max(MIN_WAIT)));
    }

    pub fn cancel(&mut self, owner: usize, name: &str) {
        self.waiting.retain(|(o, n, _)| !(*o == owner && n == name));
    }

    /// Forget a disabled plugin's timers.
    pub fn remove_all_of(&mut self, owner: usize) {
        self.waiting.retain(|(o, _, _)| *o != owner);
    }

    /// When the next timer is due.
    pub fn next(&self) -> Option<Instant> {
        self.waiting.iter().map(|(_, _, at)| *at).min()
    }

    /// The timers due by `now`, as (plugin, name), earliest first. They're
    /// done: a plugin sets one again to repeat it.
    pub fn take_due(&mut self, now: Instant) -> Vec<(usize, String)> {
        let mut due: Vec<_> = self.waiting.iter().filter(|(_, _, at)| *at <= now).cloned().collect();
        self.waiting.retain(|(_, _, at)| *at > now);
        due.sort_by_key(|(_, _, at)| *at);
        due.into_iter().map(|(owner, name, _)| (owner, name)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timers_go_off_once_in_order_and_restart_when_set_again() {
        let mut timers = Timers::default();
        let start = Instant::now();
        timers.set(1, "later".into(), Duration::from_millis(500));
        timers.set(1, "soon".into(), Duration::from_millis(100));
        timers.set(2, "soon".into(), Duration::from_millis(10));
        assert!(timers.next().unwrap() >= start + MIN_WAIT, "kept to the shortest wait");

        let due = timers.take_due(start + Duration::from_millis(200));
        assert_eq!(due, [(2, "soon".to_string()), (1, "soon".to_string())]);
        assert!(timers.take_due(start + Duration::from_millis(200)).is_empty(), "once each");

        // Setting it again starts it over.
        timers.set(1, "later".into(), Duration::from_secs(60));
        assert!(timers.take_due(start + Duration::from_secs(1)).is_empty());
        timers.remove_all_of(1);
        assert_eq!(timers.next(), None);
    }
}
