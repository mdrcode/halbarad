use halbarad_engine::EngineAction;
use halbarad_script::{PackageHint, PackageOutcome};

const ADD_LOCAL_HINT: &str = "If unable to add, you can try cloning the repo externally and referencing it via /packages add-local <path>";

pub fn format_package_outcome(outcome: PackageOutcome) -> EngineAction {
    match outcome {
        PackageOutcome::Action(action) => action,
        PackageOutcome::Notice(text) => EngineAction::Notice(text),
        PackageOutcome::Warning { message, hint } => {
            EngineAction::Warning(append_hint(message, hint))
        }
        PackageOutcome::Error { message, hint } => EngineAction::Error(append_hint(message, hint)),
    }
}

pub fn format_package_outcomes(
    outcomes: impl IntoIterator<Item = PackageOutcome>,
) -> Vec<EngineAction> {
    outcomes.into_iter().map(format_package_outcome).collect()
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
