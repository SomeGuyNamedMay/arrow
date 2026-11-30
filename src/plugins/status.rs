//! The status bar's contents that plugins and the user control: plugins'
//! segments (WIT `status` interface), and the layout the config plugin sets
//! (`config.set-status-layout`).
//!
//! The host's own segments (message, file, position, selections, mode) are
//! worked out from the editor each time the bar is drawn
//! ([`crate::components::status_bar`]), since they change with every key.
//! Plugins' segments are kept here until they change them. Each is filed
//! under its full id, `<plugin>.<id>`, which is also how the layout names it;
//! a plugin can only replace or remove its own.

use super::{BufferId, Segment};

/// Most segments one plugin may show.
const MAX_PER_PLUGIN: usize = 16;

#[derive(Clone, Default)]
pub struct Status {
    segments: Vec<PluginSegment>,
    pub layout: StatusLayout,
}

/// A segment a plugin set.
#[derive(Clone)]
pub struct PluginSegment {
    pub owner: usize,
    /// `<plugin>.<id>`.
    pub full_id: String,
    pub spec: Segment,
}

impl Status {
    /// Show `owner`'s segment, replacing its earlier one with the same id.
    pub fn set(&mut self, owner: usize, plugin_name: &str, spec: Segment) -> Result<(), String> {
        let full_id = format!("{plugin_name}.{}", spec.id);
        if let Some(existing) = self.segments.iter_mut().find(|s| s.owner == owner && s.full_id == full_id) {
            existing.spec = spec;
            return Ok(());
        }
        if self.segments.iter().filter(|s| s.owner == owner).count() >= MAX_PER_PLUGIN {
            return Err(format!("a plugin can show at most {MAX_PER_PLUGIN} status segments"));
        }
        self.segments.push(PluginSegment { owner, full_id, spec });
        Ok(())
    }

    pub fn remove(&mut self, owner: usize, id: &str) {
        self.segments.retain(|s| !(s.owner == owner && s.spec.id == id));
    }

    /// Remove every segment a plugin set, e.g. when it has been disabled.
    pub fn remove_all_of(&mut self, owner: usize) {
        self.segments.retain(|s| s.owner != owner);
    }

    /// The segments to show while `buffer` is current.
    pub fn visible(&self, buffer: BufferId) -> impl Iterator<Item = &PluginSegment> {
        self.segments
            .iter()
            .filter(move |s| s.spec.buffer.is_none_or(|only| only == buffer))
    }

    /// A segment by full id, e.g. `git.branch`.
    #[cfg(test)]
    pub fn get(&self, full_id: &str) -> Option<&PluginSegment> {
        self.segments.iter().find(|s| s.full_id == full_id)
    }
}

/// The user's arrangement, from the config plugin, by full segment id:
/// `left` runs from the left edge, `right` ends at the right edge, `hide` are
/// left out. Listed segments go there, in that order, at that edge, and are
/// kept when space is short. Others stay on their own side, by priority,
/// further in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatusLayout {
    pub left: Vec<String>,
    pub right: Vec<String>,
    pub hide: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::Side;

    fn segment(id: &str, buffer: Option<u32>) -> Segment {
        Segment {
            id: id.into(),
            text: Vec::new(),
            side: Side::Right,
            priority: 0,
            buffer,
            on_click: None,
        }
    }

    #[test]
    fn segments_belong_to_their_plugin() {
        let mut status = Status::default();
        status.set(1, "git", segment("branch", None)).unwrap();
        status.set(1, "git", segment("branch", None)).unwrap();
        assert_eq!(status.visible(0).count(), 1, "setting again replaces");
        status.set(2, "lsp", segment("errors", Some(3))).unwrap();
        assert_eq!(status.visible(0).count(), 1, "per-buffer segments only show there");
        assert_eq!(status.visible(3).count(), 2);
        assert!(status.get("git.branch").is_some());

        status.remove(2, "branch");
        assert!(status.get("git.branch").is_some(), "not another plugin's");
        status.remove_all_of(1);
        assert!(status.get("git.branch").is_none());
    }
}
