// SPDX-License-Identifier: LGPL-2.1-or-later
//! VLC Play Queue / Playlist model ported from `vlc/src/playlist/`.

use alloc::{string::String, vec::Vec};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RepeatMode {
    Off,
    One,
    All,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PlaybackOrder {
    Normal,
    Random,
}

#[derive(Clone, Debug)]
pub struct PlaylistItem {
    pub title: String,
    pub uri: String,
    pub duration_label: String,
    pub duration_ms: i64,
    pub is_builtin_stream: bool,
}

pub struct Playlist {
    pub items: Vec<PlaylistItem>,
    pub current_index: usize,
    pub repeat: RepeatMode,
    pub order: PlaybackOrder,
    pub visible: bool,
}

impl Playlist {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            current_index: 0,
            repeat: RepeatMode::Off,
            order: PlaybackOrder::Normal,
            visible: false,
        }
    }

    pub fn add_item(&mut self, item: PlaylistItem) {
        self.items.push(item);
    }

    pub fn current(&self) -> Option<&PlaylistItem> {
        self.items.get(self.current_index)
    }

    pub fn select(&mut self, idx: usize) -> bool {
        if idx < self.items.len() {
            self.current_index = idx;
            true
        } else {
            false
        }
    }

    pub fn next(&mut self, seed: u64) -> Option<usize> {
        if self.items.is_empty() {
            return None;
        }
        if self.repeat == RepeatMode::One {
            return Some(self.current_index);
        }
        if self.order == PlaybackOrder::Random && self.items.len() > 1 {
            let step = ((seed as usize) % (self.items.len() - 1)) + 1;
            self.current_index = (self.current_index + step) % self.items.len();
            return Some(self.current_index);
        }
        if self.current_index + 1 < self.items.len() {
            self.current_index += 1;
            Some(self.current_index)
        } else if self.repeat == RepeatMode::All {
            self.current_index = 0;
            Some(0)
        } else {
            None
        }
    }

    pub fn prev(&mut self) -> Option<usize> {
        if self.items.is_empty() {
            return None;
        }
        if self.current_index > 0 {
            self.current_index -= 1;
            Some(self.current_index)
        } else if self.repeat == RepeatMode::All {
            self.current_index = self.items.len() - 1;
            Some(self.current_index)
        } else {
            Some(0)
        }
    }

    pub fn cycle_repeat(&mut self) {
        self.repeat = match self.repeat {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        };
    }

    pub fn toggle_random(&mut self) {
        self.order = match self.order {
            PlaybackOrder::Normal => PlaybackOrder::Random,
            PlaybackOrder::Random => PlaybackOrder::Normal,
        };
    }
}
