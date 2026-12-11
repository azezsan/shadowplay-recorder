//! Undo and redo: the edit as it was before each change.
//!
//! A change is anything that alters the edit, so a new kind of change is
//! an undo step without anything being added here. Nothing limits how many
//! steps are kept: an edit is small.

use super::Edit;

/// An edit and every step that led to it. A video's [`Edit`] by default;
/// a screenshot's edit (#72, `picture`) has the same history.
#[derive(Clone, Debug, PartialEq)]
pub struct History<E = Edit> {
    edit: E,
    /// The edit before each change, oldest first.
    before: Vec<E>,
    /// The edit after each change that was undone, the last undone on top.
    undone: Vec<E>,
}

impl<E: Clone + PartialEq> History<E> {
    pub fn new(edit: E) -> Self {
        Self {
            edit,
            before: Vec::new(),
            undone: Vec::new(),
        }
    }

    /// The edit as it is now.
    pub fn edit(&self) -> &E {
        &self.edit
    }

    /// Changes the edit with `change`, as one undo step. A change that
    /// leaves the edit as it was is no step. Returns whether it was one.
    /// What had been undone can no longer be redone after a change.
    pub fn change(&mut self, change: impl FnOnce(&mut E)) -> bool {
        let before = self.edit.clone();
        change(&mut self.edit);
        if self.edit == before {
            return false;
        }
        self.before.push(before);
        self.undone.clear();
        true
    }

    // Speed, reverse and hold (#64).
    /// Changes the edit with `change` as part of the step before it: what
    /// a slider does while it is dragged, so that the whole drag is one
    /// undo step. With no step before it, this is a step of its own.
    /// Returns whether the edit changed.
    pub fn change_on(&mut self, change: impl FnOnce(&mut E)) -> bool {
        if self.before.is_empty() {
            return self.change(change);
        }
        let before = self.edit.clone();
        change(&mut self.edit);
        self.undone.clear();
        self.edit != before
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

// Colours (#68): a slider drag is one step.
impl<E: Clone + PartialEq> History<E> {
    /// Goes on with a change that began when the edit was `from`: changes
    /// the edit with `change`, and keeps everything done since `from` as
    /// one undo step, however many times this is called. A drag that ends
    /// where it began leaves no step. Returns whether the edit changed.
    pub fn go_on(&mut self, from: &E, change: impl FnOnce(&mut E)) -> bool {
        let before = self.edit.clone();
        change(&mut self.edit);
        let stepped = self.before.last() == Some(from);
        if stepped && self.edit == *from {
            self.before.pop();
        } else if !stepped && self.edit != *from {
            self.before.push(from.clone());
            self.undone.clear();
        }
        self.edit != before
    }
}

// ---- A change made little by little (#65) ----

impl<E: Clone + PartialEq> History<E> {
    /// Changes the edit as more of the change made last: no new undo
    /// step, so one undo takes back the whole of it. For what is done in
    /// many small moves that are one thing to the user: a word being
    /// typed, a slider or a chip being dragged. With no change before it,
    /// it is a change like any other. Returns whether the edit changed.
    pub fn amend(&mut self, change: impl FnOnce(&mut E)) -> bool {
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

    // Speed, reverse and hold (#64).
    #[test]
    fn a_change_that_goes_on_from_the_last_is_one_step_with_it() {
        let mut history = history();
        let untouched = history.edit().clone();

        // A slider dragged from 1 through 1.5 to 2 times the speed.
        assert!(history.change(|edit| _ = edit.set_speed(&[], 1.5)));
        assert!(history.change_on(|edit| _ = edit.set_speed(&[], 2.0)));
        assert_eq!(history.edit().parts[0].speed, 2.0);

        assert!(history.undo());
        assert_eq!(history.edit(), &untouched);
        assert!(!history.can_undo());
        assert!(history.redo());
        assert_eq!(history.edit().parts[0].speed, 2.0);
    }

    #[test]
    fn with_no_step_before_it_a_change_that_goes_on_is_its_own_step() {
        let mut history = history();

        assert!(history.change_on(|edit| _ = edit.set_speed(&[], 2.0)));

        assert!(history.can_undo());
    }

    // Colours (#68).
    #[test]
    fn a_change_gone_on_with_is_one_step() {
        let mut history = history();
        let whole = history.edit().clone();
        assert!(history.change(|edit| _ = edit.split(2.0)));
        let from = history.edit().clone();
        assert!(history.go_on(&from, |edit| edit.parts[0].end = 1.0));
        assert!(history.go_on(&from, |edit| edit.parts[0].end = 1.5));
        assert!(history.go_on(&from, |edit| edit.parts[0].end = 1.7));
        assert!(!history.go_on(&from, |edit| edit.parts[0].end = 1.7));
        assert_eq!(history.edit().parts[0].end, 1.7);

        assert!(history.undo());
        assert_eq!(*history.edit(), from);
        assert!(history.undo());
        assert_eq!(*history.edit(), whole);
        assert!(history.redo());
        assert!(history.redo());
        assert_eq!(history.edit().parts[0].end, 1.7);
    }

    #[test]
    fn a_change_gone_on_with_back_to_where_it_began_is_no_step() {
        let mut history = history();
        let from = history.edit().clone();
        history.go_on(&from, |edit| edit.parts[0].end = 5.0);
        assert!(history.can_undo());
        history.go_on(&from, |edit| edit.parts[0].end = 600.0);
        assert!(!history.can_undo());
        // And on again from there: a step once more, back to the start.
        history.go_on(&from, |edit| edit.parts[0].end = 7.0);
        assert!(history.undo());
        assert_eq!(*history.edit(), from);
        assert!(!history.can_undo());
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
