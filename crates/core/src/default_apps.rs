//! Contract for per-content-type default app selection.
//!
//! This module is the wire and state model for the macOS picker. It is not wired into
//! `protocol::Event` yet: the native backend and the UI both need new variants, and that
//! change belongs in one PR after the crate split is agreed. Keeping the model here means the
//! two sides can be built and tested before the transport changes.
//!
//! Rules encoded here: one operation id per user-initiated change; `Confirmed` requires a
//! readback that matches the chosen bundle; anything else is not success.

use serde::{Deserialize, Serialize};

/// A bundle identifier, e.g. `ai.storyteller.pdfcraft`.
pub type BundleId = String;

/// One candidate handler for a content type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandlerChoice {
    pub bundle_id: BundleId,
    /// Bundle URL as a string, so this model stays free of platform types.
    pub path: String,
    /// True when this is the current default for the type.
    pub current: bool,
}

/// What the launcher knows about one content type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeOptions {
    /// Lowercase extension without the dot, e.g. `pdf`.
    pub extension: String,
    /// Resolved UTI when the OS gave one; `None` when the app declared only extensions.
    pub uti: Option<String>,
    pub candidates: Vec<HandlerChoice>,
    /// True when the app's own declarations leave the type ambiguous; nothing may be chosen.
    pub ambiguous: bool,
}

impl TypeOptions {
    /// The candidates that are not marked ambiguous with the current choice.
    pub fn selectable(&self) -> Vec<&HandlerChoice> {
        if self.ambiguous {
            return Vec::new();
        }
        self.candidates.iter().collect()
    }
}

/// A user-initiated change. One id per change; a late callback echoes the id it started with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeRequest {
    pub extension: String,
    pub bundle_id: BundleId,
    pub operation: u64,
}

/// The state of one change. Only `Confirmed` means the picker may report success, and only
/// after a readback matched the chosen bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChangeState {
    Idle,
    Pending {
        operation: u64,
    },
    Confirmed {
        operation: u64,
    },
    Rejected {
        operation: u64,
    },
    Failed {
        operation: u64,
        error: String,
    },
    /// The completion arrived but no readback was possible or it did not match.
    Unverified {
        operation: u64,
    },
}

impl ChangeState {
    /// True only for a verified confirmation with the given operation id.
    pub fn confirmed(&self, operation: u64) -> bool {
        matches!(self, Self::Confirmed { operation: op } if *op == operation)
    }

    /// True while the system is still deciding; the UI must not report success.
    pub fn pending(&self) -> bool {
        matches!(self, Self::Pending { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::{ChangeState, HandlerChoice, TypeOptions};

    fn options(ambiguous: bool, candidates: &'static [(&'static str, bool)]) -> TypeOptions {
        TypeOptions {
            extension: "pdf".into(),
            uti: Some("com.adobe.pdf".into()),
            candidates: candidates
                .iter()
                .map(|(bundle_id, current)| HandlerChoice {
                    bundle_id: (*bundle_id).into(),
                    path: format!("/Applications/{bundle_id}.app"),
                    current: *current,
                })
                .collect(),
            ambiguous,
        }
    }

    #[test]
    fn an_ambiguous_type_has_no_selectable_handler() {
        let options = options(true, &[("ai.storyteller.pdfcraft", false), ("com.apple.Acrobat", false)]);
        assert!(options.selectable().is_empty());
    }

    #[test]
    fn an_unambiguous_type_offers_its_candidates() {
        let options = options(false, &[("ai.storyteller.pdfcraft", true), ("com.apple.Acrobat", false)]);
        assert_eq!(options.selectable().len(), 2);
        assert!(options.selectable()[0].current);
    }

    #[test]
    fn only_matching_operation_is_confirmed() {
        assert!(ChangeState::Confirmed { operation: 7 }.confirmed(7));
        assert!(!ChangeState::Confirmed { operation: 7 }.confirmed(8));
        assert!(!ChangeState::Unverified { operation: 7 }.confirmed(7));
        assert!(ChangeState::Pending { operation: 7 }.pending());
        assert!(!ChangeState::Failed { operation: 7, error: "denied".into() }.pending());
    }

    #[test]
    fn a_handler_carries_its_bundle_and_path() {
        let handler: HandlerChoice =
            HandlerChoice { bundle_id: "ai.storyteller.pdfcraft".into(), path: "/Applications/PdfCraft.app".into(), current: true };
        assert_eq!(handler.bundle_id, "ai.storyteller.pdfcraft");
        assert!(handler.path.ends_with(".app"));
    }
}
