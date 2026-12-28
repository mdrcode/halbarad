use halbarad_engine::EngineAction;

const ADD_LOCAL_HINT: &str = "If unable to add, you can try cloning the repo externally and referencing it via /packages add-local <path>";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageOutcome {
    Action(EngineAction),
    Notice(String),
    Warning {
        message: String,
        hint: Option<PackageHint>,
    },
    Error {
        message: String,
        hint: Option<PackageHint>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageHint {
    ResetVm,
    ResetVmThenLoad { alias: String },
    ResetVmBeforeRemove { alias: String },
    LoadPackage { alias: String },
    AddLocalFallback,
}

impl From<PackageOutcome> for EngineAction {
    fn from(outcome: PackageOutcome) -> Self {
        match outcome {
            PackageOutcome::Action(action) => action,
            PackageOutcome::Notice(text) => EngineAction::Notice(text),
            PackageOutcome::Warning { message, hint } => {
                EngineAction::Warning(append_hint(message, hint))
            }
            PackageOutcome::Error { message, hint } => {
                EngineAction::Error(append_hint(message, hint))
            }
        }
    }
}

fn append_hint(message: String, hint: Option<PackageHint>) -> String {
    match hint {
        None => message,
        Some(PackageHint::ResetVm) => format!("{message}; run /reset first"),
        Some(PackageHint::ResetVmThenLoad { alias }) => {
            format!("{message}; run /reset then /packages load {alias}")
        }
        Some(PackageHint::ResetVmBeforeRemove { alias }) => {
            format!("{message}; run /reset before removing {alias}")
        }
        Some(PackageHint::LoadPackage { alias }) => {
            format!("{message}; run /packages load {alias}")
        }
        Some(PackageHint::AddLocalFallback) => format!("{message}\n{ADD_LOCAL_HINT}"),
    }
}

impl PackageOutcome {
    pub(crate) fn notice(message: impl Into<String>) -> Self {
        Self::Notice(message.into())
    }

    pub(crate) fn warning(message: impl Into<String>) -> Self {
        Self::Warning {
            message: message.into(),
            hint: None,
        }
    }

    pub(crate) fn warning_with_hint(message: impl Into<String>, hint: Option<PackageHint>) -> Self {
        Self::Warning {
            message: message.into(),
            hint,
        }
    }

    pub(crate) fn error(message: impl Into<String>) -> Self {
        Self::Error {
            message: message.into(),
            hint: None,
        }
    }

    pub(crate) fn error_with_hint(message: impl Into<String>, hint: Option<PackageHint>) -> Self {
        Self::Error {
            message: message.into(),
            hint,
        }
    }
}
