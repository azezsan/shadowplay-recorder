//! Undo and redo: the edit as it was before each change.
//!
//! A change is anything that alters the edit, so a new kind of change is
//! an undo step without anything being added here. Nothing limits how many
//! steps are kept: an edit is small.

use super::Edit;

/// An edit and every step that led to it.
#[derive(Clone, Debug, PartialEq)]
pub struct History {
    edit: Edit,
    /// The edit before each change, oldest first.
    before: Vec<Edit>,
    /// The edit after each change that was undone, the last undone on top.
    undone: Vec<Edit>,
}

impl History {
    pub fn new(edit: Edit) -> Self {
        Self {
            edit,
            before: Vec::new(),
            undone: Vec::new(),
        }
    }

    /// The edit as it is now.
    pub fn edit(&self) -> &Edit {
        &self.edit
    }

    /// Changes the edit with `change`, as one undo step. A change that
    /// leaves the edit as it was is no step. Returns whether it was one.
    /// What had been undone can no longer be redone after a change.
    pub fn change(&mut self, change: impl FnOnce(&mut Edit)) -> bool {
        let before = self.edit.clone();
        change(&mut self.edit);
        if self.edit == before {
            return false;
        }
        self.before.push(before);
        self.undone.clear();
        true
    }

    /// Takes the last change back. Returns whether there was one.
    pub fn undo(&mut self) -> bool {
        let Some(before) = self.before.pop() else {
            return false;
        };
        self.undone.push(std::mem::replace(&mut self.edit, before));
        true
    }

    /// Makes the change last undone again. Returns whether there was one.
    pub fn redo(&mut self) -> bool {
        let Some(after) = self.undone.pop() else {
            return false;
        };
        self.before.push(std::mem::replace(&mut self.edit, after));
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.before.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }
}

// ---- A change made little by little (#65) ----

impl History {
    /// Changes the edit as more of the change made last: no new undo
    /// step, so one undo takes back the whole of it. For what is done in
    /// many small moves that are one thing to the user: a word being
    /// typed, a slider or a chip being dragged. With no change before it,
    /// it is a change like any other. Returns whether the edit changed.
    pub fn amend(&mut self, change: impl FnOnce(&mut Edit)) -> bool {
        if self.before.is_empty() {
            return self.change(change);
        }
        let before = self.edit.clone();
        change(&mut self.edit);
        if self.edit == before {
            return false;
        }
        self.undone.clear();
        true
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use super::*;

    fn history() -> History {
        let video = Path::new("video.mp4");
        History::new(Edit::of(video, Duration::from_secs(600)))
    }

    #[test]
    fn every_change_is_undone_and_redone_in_order() {
        let mut history = history();
        let untouched = history.edit().clone();
        history.change(|edit| {
            edit.split(4.0);
        });
        let split = history.edit().clone();
        history.change(|edit| {
            edit.delete(&[0]);
        });
        let deleted = history.edit().clone();

        assert!(history.undo());
        assert_eq!(history.edit(), &split);
        assert!(history.undo());
        assert_eq!(history.edit(), &untouched);
        assert!(!history.undo());

        assert!(history.redo());
        assert_eq!(history.edit(), &split);
        assert!(history.redo());
        assert_eq!(history.edit(), &deleted);
        assert!(!history.redo());
    }

    #[test]
    fn a_change_that_is_refused_is_no_step() {
        let mut history = history();

        assert!(!history.change(|edit| {
            edit.delete(&[0]);
        }));

        assert!(!history.can_undo());
    }

    #[test]
    fn a_change_after_an_undo_drops_what_could_be_redone() {
        let mut history = history();
        history.change(|edit| {
            edit.split(4.0);
        });
        history.undo();
        assert!(history.can_redo());

        history.change(|edit| {
            edit.split(9.0);
        });

        assert!(!history.can_redo());
        assert_eq!(history.edit().parts.len(), 2);
    }

    #[test]
    fn undo_has_no_limit() {
        let mut history = history();
        for step in 1..500 {
            assert!(history.change(|edit| {
                edit.split(f64::from(step));
            }));
        }

        let mut undone = 0;
        while history.undo() {
            undone += 1;
        }

        assert_eq!(undone, 499);
        assert_eq!(history.edit().parts.len(), 1);
    }

    // ---- A change made little by little (#65) ----

    #[test]
    fn what_is_amended_is_undone_with_the_change_it_went_on_from() {
        let mut history = History::new(Edit::of(Path::new("v.mp4"), Duration::from_secs(10)));
        let untouched = history.edit().clone();
        history.change(|edit| _ = edit.add_text(1.0));
        let added = history.edit().clone();

        assert!(history.change(|edit| edit.texts[0].words = "G".to_string()));
        assert!(history.amend(|edit| edit.texts[0].words = "GG".to_string()));
        assert!(!history.amend(|edit| edit.texts[0].words = "GG".to_string()));

        assert_eq!(history.edit().texts[0].words, "GG");
        assert!(history.undo());
        assert_eq!(*history.edit(), added);
        assert!(history.undo());
        assert_eq!(*history.edit(), untouched);
        assert!(history.redo());
        assert!(history.redo());
        assert_eq!(history.edit().texts[0].words, "GG");
    }

    #[test]
    fn amending_with_nothing_before_it_is_a_change() {
        let mut history = History::new(Edit::of(Path::new("v.mp4"), Duration::from_secs(10)));

        assert!(history.amend(|edit| _ = edit.add_text(1.0)));

        assert!(history.can_undo());
    }
}
