use std::io;
use std::path::{Path, PathBuf};

use halbarad_engine::EngineAction;
use halbarad_play_logs::{Template, render_transcript_to_temp};
use halbarad_slash_commands::Command;
use halbarad_transcript::{Transcript, TranscriptLine};

use crate::commands::{CommandCompletion, start_command_job_actions, usage_action};
use crate::job::JobSlot;

pub(crate) fn handle_render_transcript(
    args: &str,
    transcript: &Transcript,
    jobs: &mut JobSlot<CommandCompletion>,
) -> Vec<EngineAction> {
    handle_render_transcript_with(args, transcript, jobs, |path| open::that(path))
}

fn handle_render_transcript_with<F>(
    args: &str,
    transcript: &Transcript,
    jobs: &mut JobSlot<CommandCompletion>,
    open: F,
) -> Vec<EngineAction>
where
    F: FnOnce(&Path) -> io::Result<()> + Send + 'static,
{
    let template = if args.is_empty() {
        Template::Html
    } else {
        match Template::parse(args) {
            Some(template) => template,
            None => return vec![usage_action(Command::RenderTranscript)],
        }
    };
    let lines: Vec<TranscriptLine> = transcript.lines().cloned().collect();
    start_command_job_actions(jobs, "render transcript", async move {
        CommandCompletion::RenderTranscript(render_transcript_to_temp_and_open(
            template, &lines, open,
        ))
    })
}

fn render_transcript_to_temp_and_open(
    template: Template,
    lines: &[TranscriptLine],
    open: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<PathBuf, String> {
    let path = render_transcript_to_temp(template, lines)
        .map_err(|error| format!("render transcript failed: {error}"))?;
    open(&path).map_err(|error| {
        format!(
            "rendered transcript to {} but could not open it: {error}",
            path.display()
        )
    })?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use halbarad_config::RuntimeConfig;
    use halbarad_engine::TelnetEngine;
    use halbarad_script::ScriptedEngine;
    use halbarad_transcript::{LineKind, Timestamp};

    use super::*;
    use crate::commands::JobCompletion;

    fn transcript_with_lines() -> Transcript {
        let mut transcript = Transcript::new(10).unwrap();
        transcript
            .push_at(
                TranscriptLine::new("Hello", LineKind::ServerOutput),
                Timestamp::from_unix_millis(951_782_400_123),
            )
            .unwrap();
        transcript
            .push_at(
                TranscriptLine::new("north", LineKind::UserInput),
                Timestamp::from_unix_millis(951_782_400_250),
            )
            .unwrap();
        transcript
    }

    #[test]
    fn rejects_unknown_template_with_usage() {
        let transcript = transcript_with_lines();
        let mut jobs = JobSlot::new();

        let actions = handle_render_transcript_with("bogus", &transcript, &mut jobs, |_| Ok(()));

        assert_eq!(
            actions,
            [EngineAction::Warning(format!(
                "usage: {}",
                Command::RenderTranscript.usage()
            ))]
        );
        assert!(!jobs.is_busy());
    }

    #[tokio::test]
    async fn renders_snapshot_to_temp_file_and_opens_it() {
        let transcript = transcript_with_lines();
        let opened = Arc::new(Mutex::new(None));
        let captured = Arc::clone(&opened);
        let mut jobs = JobSlot::new();

        let actions = handle_render_transcript_with("txt", &transcript, &mut jobs, move |path| {
            *captured.lock().unwrap() = Some(path.to_path_buf());
            Ok(())
        });
        assert!(actions.is_empty());
        assert!(jobs.is_busy());

        let completion = jobs.completion().await.unwrap();
        let CommandCompletion::RenderTranscript(result) = completion else {
            panic!("expected render transcript completion");
        };
        let path = result.unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "Hello\n> north\n");
        assert_eq!(opened.lock().unwrap().as_deref(), Some(path.as_path()));

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        let mut runtime_config = RuntimeConfig::default();
        let completion = CommandCompletion::RenderTranscript(Ok(path.clone()));
        let JobCompletion::Actions(actions) = completion.complete(&mut engine, &mut runtime_config)
        else {
            panic!("expected render transcript actions");
        };
        assert_eq!(
            actions,
            [EngineAction::Notice(format!(
                "Rendered transcript: {}",
                path.display()
            ))]
        );

        std::fs::remove_file(path).unwrap();
    }
}
