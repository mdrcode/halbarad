use halbarad_engine::EngineAction;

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
