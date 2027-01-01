//! The Windows shell's clipboard capability.
//!
//! One surface owns the clipboard threads, write queueing, capture and outcome
//! polling, and the shared Size budget. Policy, echo suppression, restore
//! execution and the budget cell are private submodules, as are the Win32 ports
//! and thread wiring.

#[cfg(any(target_os = "windows", test))]
mod budget;

#[cfg(any(target_os = "windows", test))]
mod capture_policy;

#[cfg(any(target_os = "windows", test))]
mod clock;

#[cfg(any(target_os = "windows", test))]
mod echo;

#[cfg(any(target_os = "windows", test))]
mod mailbox;

#[cfg(any(target_os = "windows", test))]
mod owner;

#[cfg(target_os = "windows")]
mod platform;

#[cfg(any(target_os = "windows", test))]
mod restore;

#[cfg(any(target_os = "windows", test))]
mod supervisor;

#[cfg(any(target_os = "windows", test))]
mod timings;

#[cfg(target_os = "windows")]
mod win32_decoder;

#[cfg(target_os = "windows")]
mod win32_open;

#[cfg(target_os = "windows")]
mod win32_source;

#[cfg(all(test, target_os = "windows"))]
mod win32_tests;

#[cfg(target_os = "windows")]
use rappel_core::{CapturedContent, RestoreOutcome, ShellError, SizeBudget, WakeSignal};

/// The clipboard threads and the Size budget they read, behind one handle.
#[cfg(target_os = "windows")]
#[derive(Default)]
pub(crate) struct Clipboard {
    adapter: Option<platform::ClipboardAdapter>,
    budget: budget::SharedSizeBudget,
}

#[cfg(target_os = "windows")]
impl Clipboard {
    /// Starts the monitor and clipboard owner threads.
    ///
    /// The budget is stored before the owner thread starts, so its first
    /// capture already reads the current value.
    pub(crate) fn start(
        &mut self,
        wake: WakeSignal,
        size_budget: SizeBudget,
    ) -> Result<(), ShellError> {
        self.budget.set(size_budget);
        self.adapter = Some(platform::start(wake, self.budget.clone())?);
        Ok(())
    }

    /// Replaces the budget later captures read; no OS call happens here.
    pub(crate) fn set_size_budget(&self, size_budget: SizeBudget) {
        self.budget.set(size_budget);
    }

    /// Queues a write for the clipboard owner; no OS call happens here.
    pub(crate) fn write(&self, content: CapturedContent) -> Result<(), ShellError> {
        match &self.adapter {
            Some(adapter) => adapter.write(content),
            None => Err(ShellError::Stopped),
        }
    }

    /// Takes one capture queued by the clipboard owner, if any.
    pub(crate) fn try_take_capture(&mut self) -> Option<CapturedContent> {
        self.adapter.as_mut()?.try_take_capture()
    }

    /// Takes one restore outcome queued by the clipboard owner, if any.
    pub(crate) fn try_take_restore_outcome(&mut self) -> Option<RestoreOutcome> {
        self.adapter.as_mut()?.try_take_restore_outcome()
    }

    /// Stops both clipboard threads. Subsequent calls are harmless.
    pub(crate) fn shutdown(&mut self) {
        self.adapter.take();
    }
}

#[cfg(test)]
mod test_support {
    use std::sync::Arc;

    use rappel_core::{
        Bundle, CapturedContent, ContentFingerprint, FormatRole, Kind, Representation,
    };

    pub(crate) fn captured(representations: Vec<Representation>) -> CapturedContent {
        CapturedContent::new(
            "display",
            Kind::Other,
            Bundle::new(representations),
            None,
            ContentFingerprint::of_display_text("display"),
        )
    }

    pub(crate) fn content(formats: &[(u32, Option<&[u8]>)]) -> CapturedContent {
        let representations = formats
            .iter()
            .map(|(id, bytes)| {
                Representation::with_role(
                    *id,
                    format!("format-{id}"),
                    bytes.map(|bytes| bytes.len() as u64),
                    bytes.map(Arc::from),
                    FormatRole::Content,
                )
            })
            .collect();
        captured(representations)
    }
}
