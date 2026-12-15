//! Draft values and range checks for the settings form.
//!
//! Drafts are signed because a number input must be able to display an
//! out-of-range value while it is being edited. Nothing is committed until the
//! draft is in range, so an invalid edit never reaches the settings model.
//!
//! The form owns no range: each one is read from the core and converted to the
//! units the form shows. Only the core model is persisted, after validation.

use std::ops::RangeInclusive;

use rappel_core::{
    AGE_WINDOW_DAYS_RANGE, INTERFACE_SCALE_PERCENT_RANGE, LEFT_PANE_PERCENT_RANGE,
    MAX_ENTRIES_RANGE, SIZE_BUDGET_BYTES_RANGE, SettingChange, Settings, SizeBudget,
    WINDOW_HEIGHT_RANGE, WINDOW_WIDTH_RANGE, WindowSize,
};

const BYTES_PER_MIB: f64 = 1_048_576.0;

/// The most decimals the size budget input shows and accepts.
pub(crate) const SIZE_BUDGET_DECIMALS: usize = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NumberField {
    LeftPanePercent,
    WindowWidth,
    WindowHeight,
    MaxEntries,
    SizeBudgetMib,
    AgeWindowDays,
    InterfaceScalePercent,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SettingsForm {
    left_pane_percent: i64,
    window_width: i64,
    window_height: i64,
    max_entries: i64,
    size_budget_mib: f64,
    age_window_days: i64,
    interface_scale_percent: i64,
    committed_window: WindowSize,
}

impl SettingsForm {
    pub(crate) fn from_settings(settings: &Settings) -> Self {
        Self {
            left_pane_percent: i64::from(settings.left_pane_percent),
            window_width: i64::from(settings.window_width),
            window_height: i64::from(settings.window_height),
            max_entries: i64::from(settings.max_entries),
            size_budget_mib: shown_mib(settings.size_budget.bytes()),
            age_window_days: i64::from(settings.age_window_days),
            interface_scale_percent: i64::from(settings.interface_scale_percent),
            committed_window: WindowSize {
                width: settings.window_width,
                height: settings.window_height,
            },
        }
    }

    /// A field's draft in the units the form shows.
    pub(crate) fn draft(&self, field: NumberField) -> f64 {
        match field {
            NumberField::LeftPanePercent => self.left_pane_percent as f64,
            NumberField::WindowWidth => self.window_width as f64,
            NumberField::WindowHeight => self.window_height as f64,
            NumberField::MaxEntries => self.max_entries as f64,
            NumberField::SizeBudgetMib => self.size_budget_mib,
            NumberField::AgeWindowDays => self.age_window_days as f64,
            NumberField::InterfaceScalePercent => self.interface_scale_percent as f64,
        }
    }

    /// The whole-number draft of a field, or `None` for the size budget,
    /// whose draft is in fractional MiB.
    pub(crate) fn draft_mut(&mut self, field: NumberField) -> Option<&mut i64> {
        match field {
            NumberField::LeftPanePercent => Some(&mut self.left_pane_percent),
            NumberField::WindowWidth => Some(&mut self.window_width),
            NumberField::WindowHeight => Some(&mut self.window_height),
            NumberField::MaxEntries => Some(&mut self.max_entries),
            NumberField::SizeBudgetMib => None,
            NumberField::AgeWindowDays => Some(&mut self.age_window_days),
            NumberField::InterfaceScalePercent => Some(&mut self.interface_scale_percent),
        }
    }

    pub(crate) fn size_budget_draft_mut(&mut self) -> &mut f64 {
        &mut self.size_budget_mib
    }

    #[cfg(test)]
    pub(crate) fn set_draft(&mut self, field: NumberField, value: i64) {
        *self.draft_mut(field).expect("a whole-number field") = value;
    }

    /// The largest value a field's input accepts, for a field whose range has
    /// no maximum worth reporting.
    pub(crate) fn input_cap(field: NumberField) -> Option<i64> {
        match field {
            NumberField::WindowWidth => Some(i64::from(*WINDOW_WIDTH_RANGE.end())),
            NumberField::WindowHeight => Some(i64::from(*WINDOW_HEIGHT_RANGE.end())),
            _ => None,
        }
    }

    fn range(field: NumberField) -> RangeInclusive<f64> {
        match field {
            NumberField::LeftPanePercent => whole_range(&LEFT_PANE_PERCENT_RANGE),
            NumberField::WindowWidth => whole_range(&WINDOW_WIDTH_RANGE),
            NumberField::WindowHeight => whole_range(&WINDOW_HEIGHT_RANGE),
            NumberField::MaxEntries => whole_range(&MAX_ENTRIES_RANGE),
            NumberField::SizeBudgetMib => {
                mib_from_bytes(*SIZE_BUDGET_BYTES_RANGE.start())
                    ..=mib_from_bytes(*SIZE_BUDGET_BYTES_RANGE.end())
            }
            NumberField::AgeWindowDays => whole_range(&AGE_WINDOW_DAYS_RANGE),
            NumberField::InterfaceScalePercent => whole_range(&INTERFACE_SCALE_PERCENT_RANGE),
        }
    }

    fn is_in_range(&self, field: NumberField) -> bool {
        Self::range(field).contains(&self.draft(field))
    }

    pub(crate) fn validation_message(&self, field: NumberField) -> Option<String> {
        if self.is_in_range(field) {
            return None;
        }
        let range = Self::range(field);
        if self.draft(field) < *range.start() {
            Some(format!("Must be at least {}", range.start()))
        } else {
            Some(format!("Must be at most {}", range.end()))
        }
    }

    /// Turns the current draft into a change, or `None` while it is out of
    /// range. A window side is sent with the other side's committed value,
    /// which an out-of-range draft for that side does not replace.
    pub(crate) fn change(&self, field: NumberField) -> Option<SettingChange> {
        if !self.is_in_range(field) {
            return None;
        }
        let WindowSize { width, height } = self.committed_window;
        let change = match field {
            NumberField::LeftPanePercent => {
                SettingChange::LeftPanePercent(self.left_pane_percent as u8)
            }
            NumberField::WindowWidth => SettingChange::WindowSize {
                width: self.window_width as u32,
                height,
            },
            NumberField::WindowHeight => SettingChange::WindowSize {
                width,
                height: self.window_height as u32,
            },
            NumberField::MaxEntries => SettingChange::MaxEntries(self.max_entries as u32),
            NumberField::SizeBudgetMib => SettingChange::SizeBudget(SizeBudget::new(
                (self.size_budget_mib * BYTES_PER_MIB).round() as u64,
            )),
            NumberField::AgeWindowDays => SettingChange::AgeWindowDays(self.age_window_days as u32),
            NumberField::InterfaceScalePercent => {
                SettingChange::InterfaceScalePercent(self.interface_scale_percent as u16)
            }
        };
        Some(change)
    }

    /// Records a window size the settings accepted, so the next edit of one
    /// side is sent with it.
    pub(crate) fn commit_window_size(&mut self, size: WindowSize) {
        self.committed_window = size;
    }

    /// Shows a left-pane percent that was stored without this form, such as
    /// by the right-pane visibility pill.
    pub(crate) fn show_left_pane_percent(&mut self, percent: u8) {
        self.left_pane_percent = i64::from(percent);
    }

    /// Shows an interface scale that was changed without this form, such as
    /// by a keyboard zoom shortcut.
    pub(crate) fn show_interface_scale_percent(&mut self, percent: u16) {
        self.interface_scale_percent = i64::from(percent);
    }
}

fn whole_range<T: Copy + Into<f64>>(range: &RangeInclusive<T>) -> RangeInclusive<f64> {
    (*range.start()).into()..=(*range.end()).into()
}

fn mib_from_bytes(bytes: u64) -> f64 {
    bytes as f64 / BYTES_PER_MIB
}

/// The budget as its input shows it. The input re-reads its shown text when it
/// loses focus, so a draft finer than that text would change, and be
/// committed, without being edited.
fn shown_mib(bytes: u64) -> f64 {
    let scale = 10_f64.powi(SIZE_BUDGET_DECIMALS as i32);
    (mib_from_bytes(bytes) * scale).round() / scale
}

#[cfg(test)]
mod tests {
    use rappel_core::{SettingChange, Settings, SizeBudget, WindowSize};

    use super::{NumberField, SettingsForm};

    #[test]
    fn drafts_start_at_the_shipped_values() {
        let defaults = Settings::default();
        let form = SettingsForm::from_settings(&defaults);
        assert_eq!(form.draft(NumberField::LeftPanePercent), 35.0);
        assert_eq!(form.draft(NumberField::WindowWidth), 800.0);
        assert_eq!(form.draft(NumberField::WindowHeight), 600.0);
        assert_eq!(form.draft(NumberField::MaxEntries), 1000.0);
        assert_eq!(form.draft(NumberField::SizeBudgetMib), 256.0);
        assert_eq!(form.draft(NumberField::AgeWindowDays), 30.0);
        assert_eq!(form.draft(NumberField::InterfaceScalePercent), 100.0);
    }

    #[test]
    fn interface_scale_draft_starts_at_the_settings_value() {
        let settings = Settings {
            interface_scale_percent: 150,
            ..Settings::default()
        };
        let form = SettingsForm::from_settings(&settings);
        assert_eq!(form.draft(NumberField::InterfaceScalePercent), 150.0);
    }

    #[test]
    fn a_live_interface_scale_change_refreshes_the_form_draft() {
        let mut form = SettingsForm::from_settings(&Settings::default());

        form.show_interface_scale_percent(140);

        assert_eq!(form.draft(NumberField::InterfaceScalePercent), 140.0);
        assert_eq!(
            form.change(NumberField::InterfaceScalePercent),
            Some(SettingChange::InterfaceScalePercent(140))
        );
    }

    #[test]
    fn only_in_range_drafts_commit() {
        let mut form = SettingsForm::from_settings(&Settings::default());

        form.set_draft(NumberField::WindowWidth, 100);
        assert_eq!(form.change(NumberField::WindowWidth), None);

        form.set_draft(NumberField::WindowWidth, 900);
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
        *form.size_budget_draft_mut() = 1.5;
        assert_eq!(
            form.change(NumberField::SizeBudgetMib),
            Some(SettingChange::SizeBudget(SizeBudget::new(1_572_864)))
        );
    }

    #[test]
    fn a_size_budget_draft_outside_one_mib_to_one_gib_is_not_committed() {
        let mut form = SettingsForm::from_settings(&Settings::default());

        *form.size_budget_draft_mut() = 0.5;
        assert_eq!(
            form.validation_message(NumberField::SizeBudgetMib),
            Some("Must be at least 1".to_owned())
        );
        assert_eq!(form.change(NumberField::SizeBudgetMib), None);

        *form.size_budget_draft_mut() = 1025.0;
        assert_eq!(
            form.validation_message(NumberField::SizeBudgetMib),
            Some("Must be at most 1024".to_owned())
        );
        assert_eq!(form.change(NumberField::SizeBudgetMib), None);
    }

    #[test]
    fn a_size_budget_that_is_not_a_whole_mib_shows_its_fraction() {
        let settings = Settings {
            size_budget: SizeBudget::new(1_572_864),
            ..Settings::default()
        };
        let form = SettingsForm::from_settings(&settings);
        assert_eq!(form.draft(NumberField::SizeBudgetMib), 1.5);
    }

    #[test]
    fn a_size_budget_is_drafted_at_the_decimals_its_input_shows() {
        for (bytes, shown) in [(1_048_577, 1.0), (12_345_678, 11.77)] {
            let settings = Settings {
                size_budget: SizeBudget::new(bytes),
                ..Settings::default()
            };
            let form = SettingsForm::from_settings(&settings);
            assert_eq!(
                form.draft(NumberField::SizeBudgetMib),
                shown,
                "{bytes} bytes"
            );
        }
    }

    #[test]
    fn an_interface_scale_outside_20_to_500_shows_validation_and_does_not_commit() {
        let mut form = SettingsForm::from_settings(&Settings::default());

        form.set_draft(NumberField::InterfaceScalePercent, 19);
        assert_eq!(
            form.validation_message(NumberField::InterfaceScalePercent),
            Some("Must be at least 20".to_owned())
        );
        assert_eq!(form.change(NumberField::InterfaceScalePercent), None);

        form.set_draft(NumberField::InterfaceScalePercent, 501);
        assert_eq!(
            form.validation_message(NumberField::InterfaceScalePercent),
            Some("Must be at most 500".to_owned())
        );
        assert_eq!(form.change(NumberField::InterfaceScalePercent), None);
    }

    #[test]
    fn interface_scale_boundaries_and_in_range_drafts_commit() {
        let mut form = SettingsForm::from_settings(&Settings::default());

        for percent in [20, 150, 500] {
            form.set_draft(NumberField::InterfaceScalePercent, percent);
            assert_eq!(
                form.validation_message(NumberField::InterfaceScalePercent),
                None,
                "{percent}"
            );
            assert_eq!(
                form.change(NumberField::InterfaceScalePercent),
                Some(SettingChange::InterfaceScalePercent(percent as u16)),
                "{percent}"
            );
        }
        assert_eq!(
            SettingsForm::input_cap(NumberField::InterfaceScalePercent),
            None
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

        assert_eq!(
            SettingsForm::input_cap(NumberField::WindowWidth),
            Some(u32::MAX as i64)
        );
        assert_eq!(SettingsForm::input_cap(NumberField::MaxEntries), None);

        form.set_draft(NumberField::LeftPanePercent, 101);
        assert_eq!(
            form.validation_message(NumberField::LeftPanePercent),
            Some("Must be at most 100".to_owned())
        );
    }
}
