//! Draft values and range checks for the settings form.
//!
//! Drafts are signed because a number input must be able to display an
//! out-of-range value while it is being edited. Nothing is committed until the
//! draft is in range, so an invalid edit never reaches the settings model.
//!
//! The draft ranges mirror the persisted bounds in the core, expressed in the
//! units the form shows. Only the core model is persisted, after validation.

use rappel_core::{
    MAX_LEFT_PANE_PERCENT, MIN_AGE_WINDOW_DAYS, MIN_LEFT_PANE_PERCENT, MIN_MAX_ENTRIES,
    MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, SettingChange, Settings, SizeBudget, WindowSize,
};

const BYTES_PER_MIB: i64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NumberField {
    LeftPanePercent,
    WindowWidth,
    WindowHeight,
    MaxEntries,
    SizeBudgetMib,
    AgeWindowDays,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SettingsForm {
    left_pane_percent: i64,
    window_width: i64,
    window_height: i64,
    max_entries: i64,
    size_budget_mib: i64,
    age_window_days: i64,
    committed_window: WindowSize,
}

impl SettingsForm {
    pub(crate) fn from_settings(settings: &Settings) -> Self {
        Self {
            left_pane_percent: i64::from(settings.left_pane_percent),
            window_width: i64::from(settings.window_width),
            window_height: i64::from(settings.window_height),
            max_entries: i64::from(settings.max_entries),
            size_budget_mib: (settings.size_budget.bytes() / BYTES_PER_MIB as u64) as i64,
            age_window_days: i64::from(settings.age_window_days),
            committed_window: WindowSize {
                width: settings.window_width,
                height: settings.window_height,
            },
        }
    }

    pub(crate) fn draft(&self, field: NumberField) -> i64 {
        match field {
            NumberField::LeftPanePercent => self.left_pane_percent,
            NumberField::WindowWidth => self.window_width,
            NumberField::WindowHeight => self.window_height,
            NumberField::MaxEntries => self.max_entries,
            NumberField::SizeBudgetMib => self.size_budget_mib,
            NumberField::AgeWindowDays => self.age_window_days,
        }
    }

    pub(crate) fn draft_mut(&mut self, field: NumberField) -> &mut i64 {
        match field {
            NumberField::LeftPanePercent => &mut self.left_pane_percent,
            NumberField::WindowWidth => &mut self.window_width,
            NumberField::WindowHeight => &mut self.window_height,
            NumberField::MaxEntries => &mut self.max_entries,
            NumberField::SizeBudgetMib => &mut self.size_budget_mib,
            NumberField::AgeWindowDays => &mut self.age_window_days,
        }
    }

    #[cfg(test)]
    pub(crate) fn set_draft(&mut self, field: NumberField, value: i64) {
        *self.draft_mut(field) = value;
    }

    fn range(field: NumberField) -> (i64, i64) {
        match field {
            NumberField::LeftPanePercent => (
                i64::from(MIN_LEFT_PANE_PERCENT),
                i64::from(MAX_LEFT_PANE_PERCENT),
            ),
            NumberField::WindowWidth => (i64::from(MIN_WINDOW_WIDTH), i64::MAX),
            NumberField::WindowHeight => (i64::from(MIN_WINDOW_HEIGHT), i64::MAX),
            NumberField::MaxEntries => (i64::from(MIN_MAX_ENTRIES), i64::from(u32::MAX)),
            NumberField::SizeBudgetMib => (1, i64::MAX / BYTES_PER_MIB),
            NumberField::AgeWindowDays => (i64::from(MIN_AGE_WINDOW_DAYS), i64::from(u32::MAX)),
        }
    }

    pub(crate) fn validated(&self, field: NumberField) -> Option<i64> {
        let value = self.draft(field);
        let (min, max) = Self::range(field);
        (min..=max).contains(&value).then_some(value)
    }

    pub(crate) fn validation_message(&self, field: NumberField) -> Option<String> {
        if self.validated(field).is_some() {
            return None;
        }
        let (min, max) = Self::range(field);
        if self.draft(field) < min {
            Some(format!("Must be at least {min}"))
        } else {
            Some(format!("Must be at most {max}"))
        }
    }

    /// Turns the current draft into a change, or `None` while it is out of
    /// range. A window side is sent with the other side's committed value,
    /// which an out-of-range draft for that side does not replace.
    pub(crate) fn change(&self, field: NumberField) -> Option<SettingChange> {
        let value = self.validated(field)?;
        let WindowSize { width, height } = self.committed_window;
        let change = match field {
            NumberField::LeftPanePercent => SettingChange::LeftPanePercent(value as u8),
            NumberField::WindowWidth => SettingChange::WindowSize {
                width: value as u32,
                height,
            },
            NumberField::WindowHeight => SettingChange::WindowSize {
                width,
                height: value as u32,
            },
            NumberField::MaxEntries => SettingChange::MaxEntries(value as u32),
            NumberField::SizeBudgetMib => {
                SettingChange::SizeBudget(SizeBudget::new((value as u64) * BYTES_PER_MIB as u64))
            }
            NumberField::AgeWindowDays => SettingChange::AgeWindowDays(value as u32),
        };
        Some(change)
    }

    /// Records a window size the settings accepted, so the next edit of one
    /// side is sent with it.
    pub(crate) fn commit_window_size(&mut self, size: WindowSize) {
        self.committed_window = size;
    }
}

#[cfg(test)]
mod tests {
    use rappel_core::{SettingChange, Settings, SizeBudget, WindowSize};

    use super::{NumberField, SettingsForm};

    #[test]
    fn drafts_start_at_the_shipped_values() {
        let defaults = Settings::default();
        let form = SettingsForm::from_settings(&defaults);
        assert_eq!(form.draft(NumberField::LeftPanePercent), 34);
        assert_eq!(form.draft(NumberField::WindowWidth), 800);
        assert_eq!(form.draft(NumberField::WindowHeight), 600);
        assert_eq!(form.draft(NumberField::MaxEntries), 1000);
        assert_eq!(form.draft(NumberField::SizeBudgetMib), 10);
        assert_eq!(form.draft(NumberField::AgeWindowDays), 30);
    }

    #[test]
    fn only_in_range_drafts_commit() {
        let mut form = SettingsForm::from_settings(&Settings::default());

        form.set_draft(NumberField::WindowWidth, 100);
        assert_eq!(form.validated(NumberField::WindowWidth), None);
        assert_eq!(form.change(NumberField::WindowWidth), None);

        form.set_draft(NumberField::WindowWidth, 900);
        assert_eq!(form.validated(NumberField::WindowWidth), Some(900));
        assert_eq!(
            form.change(NumberField::WindowWidth),
            Some(SettingChange::WindowSize {
                width: 900,
                height: 600,
            })
        );
    }

    #[test]
    fn a_window_side_commits_with_the_other_side_last_committed() {
        let mut form = SettingsForm::from_settings(&Settings::default());
        form.commit_window_size(WindowSize {
            width: 800,
            height: 700,
        });
        form.set_draft(NumberField::WindowHeight, 10);
        assert_eq!(form.change(NumberField::WindowHeight), None);

        form.set_draft(NumberField::WindowWidth, 900);
        assert_eq!(
            form.change(NumberField::WindowWidth),
            Some(SettingChange::WindowSize {
                width: 900,
                height: 700,
            })
        );
    }

    #[test]
    fn a_window_side_is_not_remembered_until_committed() {
        let mut form = SettingsForm::from_settings(&Settings::default());
        form.set_draft(NumberField::WindowWidth, 900);
        form.change(NumberField::WindowWidth);

        form.set_draft(NumberField::WindowHeight, 700);
        assert_eq!(
            form.change(NumberField::WindowHeight),
            Some(SettingChange::WindowSize {
                width: 800,
                height: 700,
            })
        );
    }

    #[test]
    fn size_budget_mib_commits_as_text_bytes() {
        let mut form = SettingsForm::from_settings(&Settings::default());
        form.set_draft(NumberField::SizeBudgetMib, 3);
        assert_eq!(
            form.change(NumberField::SizeBudgetMib),
            Some(SettingChange::SizeBudget(SizeBudget::new(3 * 1024 * 1024)))
        );
    }

    #[test]
    fn validation_text_is_scoped_to_the_out_of_range_field() {
        let mut form = SettingsForm::from_settings(&Settings::default());
        assert!(form.validation_message(NumberField::WindowHeight).is_none());
        form.set_draft(NumberField::WindowHeight, 10);
        assert_eq!(
            form.validation_message(NumberField::WindowHeight),
            Some("Must be at least 300".to_owned())
        );
        form.set_draft(NumberField::WindowHeight, 1100);
        assert!(form.validation_message(NumberField::WindowHeight).is_none());
        assert!(form.validation_message(NumberField::WindowWidth).is_none());

        form.set_draft(NumberField::WindowWidth, i64::MAX);
        assert!(form.validation_message(NumberField::WindowWidth).is_none());

        form.set_draft(NumberField::LeftPanePercent, 101);
        assert_eq!(
            form.validation_message(NumberField::LeftPanePercent),
            Some("Must be at most 100".to_owned())
        );
    }
}
