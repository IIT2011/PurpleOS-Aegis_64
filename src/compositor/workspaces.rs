//! Bounded workspace identity and labels for the native desktop.

pub const WORKSPACE_COUNT: u8 = 4;

pub const WORKSPACES: [&str; WORKSPACE_COUNT as usize] = ["Main", "Work", "Media", "Tools"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkspaceId(u8);

impl WorkspaceId {
    pub const MAIN: Self = Self(0);

    pub const fn new(index: u8) -> Option<Self> {
        if index < WORKSPACE_COUNT {
            Some(Self(index))
        } else {
            None
        }
    }

    pub const fn index(self) -> u8 {
        self.0
    }

    pub const fn name(self) -> &'static str {
        WORKSPACES[self.0 as usize]
    }
}

impl Default for WorkspaceId {
    fn default() -> Self {
        Self::MAIN
    }
}
