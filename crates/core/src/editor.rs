use crate::descriptor::validate_part_name;
use crate::error::CoreError;
use crate::manifest::ProjectManifest;
use crate::model::{PartDeclaration, PlaybackMode, RepeatCount, RgbColor};
use crate::validator::{MAX_DIMENSION, MAX_FPS};

const HISTORY_LIMIT: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub label: String,
    pub manifest: ProjectManifest,
}

/// Undo/Redo session wrapper around a lightweight `ProjectManifest`.
/// Never duplicates raw image buffers in memory — only snapshots the JSON-serializable manifest metadata.
#[derive(Debug, Clone)]
pub struct EditableProjectSession {
    current: ProjectManifest,
    saved: ProjectManifest,
    undo_stack: Vec<HistoryEntry>,
    redo_stack: Vec<HistoryEntry>,
}

fn invalid(message: impl Into<String>) -> CoreError {
    CoreError::InvalidDescriptor(message.into())
}

impl EditableProjectSession {
    /// Start editing a project whose current state is already on disk.
    pub fn new(initial: ProjectManifest) -> Self {
        Self {
            saved: initial.clone(),
            current: initial,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn current(&self) -> &ProjectManifest {
        &self.current
    }

    /// Whether the project differs from what was last saved. Undoing back to
    /// the saved state makes it clean again.
    pub fn is_dirty(&self) -> bool {
        self.current != self.saved
    }

    pub fn mark_saved(&mut self) {
        self.saved = self.current.clone();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Label of the edit that `undo` would revert.
    pub fn undo_label(&self) -> Option<&str> {
        self.undo_stack.last().map(|e| e.label.as_str())
    }

    /// Label of the edit that `redo` would apply again.
    pub fn redo_label(&self) -> Option<&str> {
        self.redo_stack.last().map(|e| e.label.as_str())
    }

    pub fn undo(&mut self) -> Option<String> {
        let entry = self.undo_stack.pop()?;
        let undone = std::mem::replace(&mut self.current, entry.manifest);
        self.redo_stack.push(HistoryEntry {
            label: entry.label.clone(),
            manifest: undone,
        });
        Some(entry.label)
    }

    pub fn redo(&mut self) -> Option<String> {
        let entry = self.redo_stack.pop()?;
        let previous = std::mem::replace(&mut self.current, entry.manifest);
        self.undo_stack.push(HistoryEntry {
            label: entry.label.clone(),
            manifest: previous,
        });
        Some(entry.label)
    }

    /// Apply one undoable change.
    ///
    /// The change works on a copy: if it fails nothing happens, and if it
    /// turns out to change nothing no history entry is recorded. Returns
    /// whether the project changed.
    pub fn edit(
        &mut self,
        label: impl Into<String>,
        change: impl FnOnce(&mut ProjectManifest) -> Result<(), CoreError>,
    ) -> Result<bool, CoreError> {
        let mut next = self.current.clone();
        change(&mut next)?;
        next.normalize_parts();
        next.validate_schema_and_paths()?;
        if next == self.current {
            return Ok(false);
        }
        self.undo_stack.push(HistoryEntry {
            label: label.into(),
            manifest: std::mem::replace(&mut self.current, next),
        });
        if self.undo_stack.len() > HISTORY_LIMIT {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
        Ok(true)
    }

    pub fn set_dimensions(&mut self, width: u32, height: u32) -> Result<bool, CoreError> {
        let range = 1..=MAX_DIMENSION;
        if !range.contains(&width) || !range.contains(&height) {
            return Err(invalid(format!(
                "width and height must be between 1 and {MAX_DIMENSION}"
            )));
        }
        self.edit(format!("Set size to {width}x{height}"), |m| {
            m.descriptor.width = width;
            m.descriptor.height = height;
            Ok(())
        })
    }

    pub fn set_fps(&mut self, fps: u32) -> Result<bool, CoreError> {
        if !(1..=MAX_FPS).contains(&fps) {
            return Err(invalid(format!(
                "frame rate must be between 1 and {MAX_FPS}"
            )));
        }
        self.edit(format!("Set frame rate to {fps}"), |m| {
            m.descriptor.fps = fps;
            Ok(())
        })
    }

    /// Change one part declaration, addressed by its position in `desc.txt`.
    pub fn edit_part(
        &mut self,
        part_index: usize,
        change: impl FnOnce(&mut PartDeclaration),
    ) -> Result<bool, CoreError> {
        let Some(decl) = self.current.descriptor.parts.get(part_index) else {
            return Err(invalid("no part is selected"));
        };
        if decl.is_system() {
            return Err(invalid("the $SYSTEM part has no settings"));
        }
        self.edit(format!("Edit part '{}'", decl.path), |m| {
            change(&mut m.descriptor.parts[part_index]);
            Ok(())
        })
    }

    pub fn set_part_playback(
        &mut self,
        part_index: usize,
        mode: PlaybackMode,
        repeat: RepeatCount,
        pause_frames: u32,
        background_color: Option<RgbColor>,
    ) -> Result<bool, CoreError> {
        self.edit_part(part_index, |decl| {
            decl.mode = mode;
            decl.repeat = repeat;
            decl.pause_frames = pause_frames;
            decl.background_color = background_color;
        })
    }

    /// Append an empty part. It needs frames before the project can be built.
    pub fn add_part(&mut self, name: &str) -> Result<bool, CoreError> {
        let name = name.trim();
        validate_part_name(name)?;
        // Part directories must stay distinct on case-insensitive filesystems.
        let taken = |p: &PartDeclaration| p.path.eq_ignore_ascii_case(name);
        if self.current.descriptor.parts.iter().any(taken) {
            return Err(invalid(format!("a part named '{name}' already exists")));
        }
        self.edit(format!("Add part '{name}'"), |m| {
            m.descriptor.parts.push(PartDeclaration::simple(name));
            // Never resurrect leftovers of an undeclared part with this name.
            m.parts.retain(|p| p.name != name);
            Ok(())
        })
    }

    pub fn remove_part(&mut self, part_index: usize) -> Result<bool, CoreError> {
        let parts = &self.current.descriptor.parts;
        let Some(decl) = parts.get(part_index) else {
            return Err(invalid("no part is selected"));
        };
        if parts.len() == 1 {
            return Err(invalid("an animation needs at least one part"));
        }
        let name = decl.path.clone();
        self.edit(format!("Remove part '{name}'"), |m| {
            m.descriptor.parts.remove(part_index);
            // Another declaration may still play the same frames.
            if !m.descriptor.parts.iter().any(|p| p.path == name) {
                m.parts.retain(|p| p.name != name);
            }
            Ok(())
        })
    }

    pub fn move_part(&mut self, from: usize, to: usize) -> Result<bool, CoreError> {
        let count = self.current.descriptor.parts.len();
        if from >= count || to >= count {
            return Err(invalid("part position is out of range"));
        }
        self.edit("Reorder parts", |m| {
            let decl = m.descriptor.parts.remove(from);
            m.descriptor.parts.insert(to, decl);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{
        FrameAssetRef, MagiskExportSettings, ProjectPart, SamsungExportSettings, TransformSettings,
        CURRENT_SCHEMA_VERSION,
    };
    use crate::model::AnimationDescriptor;

    fn project() -> ProjectManifest {
        let mut system = PartDeclaration::simple("$SYSTEM");
        system.mode = PlaybackMode::SystemFallback;
        ProjectManifest {
            schema_version: CURRENT_SCHEMA_VERSION,
            name: "edit_test".to_string(),
            descriptor: AnimationDescriptor {
                width: 1080,
                height: 2400,
                fps: 60,
                show_progress: false,
                dynamic_colors: None,
                // `a` is played twice, with `$SYSTEM` in between.
                parts: vec![
                    PartDeclaration::simple("a"),
                    system,
                    PartDeclaration::simple("a"),
                    PartDeclaration::simple("b"),
                ],
                preserved_directives: vec![],
            },
            parts: ["a", "b"]
                .map(|name| ProjectPart {
                    name: name.to_string(),
                    frames: vec![FrameAssetRef {
                        relative_path: format!("assets/{name}/0.png"),
                        trim: None,
                    }],
                    audio_relative_path: None,
                })
                .to_vec(),
            transforms: TransformSettings::default(),
            magisk: MagiskExportSettings::default(),
            samsung: SamsungExportSettings::default(),
            source_archive: None,
            import_warnings: vec![],
        }
    }

    #[test]
    fn undo_and_redo_restore_exact_project_state_and_dirty_flag() {
        let initial = project();
        let mut session = EditableProjectSession::new(initial.clone());
        assert!(!session.is_dirty());
        session.set_fps(30).unwrap();
        session.set_dimensions(720, 1280).unwrap();
        assert!(session.is_dirty());
        assert_eq!(session.undo_label(), Some("Set size to 720x1280"));
        session.undo();
        session.undo();
        assert_eq!(session.current(), &initial);
        assert!(!session.is_dirty(), "back to the saved state");
        assert!(session.undo().is_none());
        session.redo();
        assert_eq!(session.current().descriptor.fps, 30);
        session.mark_saved();
        assert!(!session.is_dirty());
        session.undo();
        assert!(session.is_dirty());
    }

    #[test]
    fn failed_and_empty_edits_leave_no_history() {
        let mut session = EditableProjectSession::new(project());
        assert!(!session.set_fps(60).unwrap());
        assert!(session.set_fps(0).is_err());
        assert!(session.set_fps(1000).is_err());
        assert!(session.add_part("A").is_err(), "case-insensitive clash");
        assert!(session.add_part("my part").is_err());
        assert!(session.edit_part(1, |p| p.pause_frames = 3).is_err());
        let unsafe_edit = session.edit("bad", |m| {
            m.parts[0].frames[0].relative_path = "../x.png".to_string();
            Ok(())
        });
        assert!(unsafe_edit.is_err());
        assert!(!session.can_undo());
        assert_eq!(session.current(), &project());
    }

    #[test]
    fn removing_one_use_of_a_shared_part_keeps_its_frames() {
        let mut session = EditableProjectSession::new(project());
        session.remove_part(0).unwrap();
        assert!(session.current().part("a").is_some());
        session.remove_part(1).unwrap();
        assert!(session.current().part("a").is_none());
        assert!(session.current().part("b").is_some());
        session.remove_part(0).unwrap();
        assert!(session.remove_part(0).is_err());
    }

    #[test]
    fn new_parts_start_empty_and_can_be_moved() {
        let mut session = EditableProjectSession::new(project());
        session.add_part("outro").unwrap();
        assert!(session.current().part("outro").unwrap().frames.is_empty());
        session.move_part(4, 0).unwrap();
        assert_eq!(session.current().descriptor.parts[0].path, "outro");
        assert!(session.move_part(0, 9).is_err());
    }

    #[test]
    fn history_is_bounded() {
        let mut session = EditableProjectSession::new(project());
        for i in 0..HISTORY_LIMIT as u32 + 20 {
            session.set_dimensions(i + 1, 10).unwrap();
        }
        assert_eq!(session.undo_stack.len(), HISTORY_LIMIT);
    }
}
