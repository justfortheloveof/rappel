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
    MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, Settings, SizeBudget,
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

    /// Commits the current draft, returning whether it was in range.
    pub(crate) fn try_apply(&self, field: NumberField, settings: &mut Settings) -> bool {
        let Some(value) = self.validated(field) else {
            return false;
        };
        match field {
            NumberField::LeftPanePercent => settings.left_pane_percent = value as u8,
            NumberField::WindowWidth => settings.window_width = value as u32,
            NumberField::WindowHeight => settings.window_height = value as u32,
            NumberField::MaxEntries => settings.max_entries = value as u32,
            NumberField::SizeBudgetMib => {
                settings.size_budget = SizeBudget::new((value as u64) * BYTES_PER_MIB as u64);
            }
            NumberField::AgeWindowDays => settings.age_window_days = value as u32,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use rappel_core::{Settings, SizeBudget};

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
        let mut defaults = Settings::default();
        let mut form = SettingsForm::from_settings(&defaults);

        form.set_draft(NumberField::WindowWidth, 100);
        assert_eq!(form.validated(NumberField::WindowWidth), None);
        assert!(!form.try_apply(NumberField::WindowWidth, &mut defaults));
        assert_eq!(defaults.window_width, 800);

        form.set_draft(NumberField::WindowWidth, 900);
        assert_eq!(form.validated(NumberField::WindowWidth), Some(900));
        assert!(form.try_apply(NumberField::WindowWidth, &mut defaults));
        assert_eq!(defaults.window_width, 900);
    }

    #[test]
    fn size_budget_mib_commits_as_text_bytes() {
        let mut settings = Settings::default();
        let mut form = SettingsForm::from_settings(&settings);
        form.set_draft(NumberField::SizeBudgetMib, 3);
        assert!(form.try_apply(NumberField::SizeBudgetMib, &mut settings));
        assert_eq!(settings.size_budget, SizeBudget::new(3 * 1024 * 1024));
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
