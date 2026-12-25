/// Minimal output surface used by the renderer.
///
/// The shell/supervisor owns terminal lifecycle (raw mode, input streams, and
/// overlays); the renderer writes main-screen frames and queries size.
pub trait TerminalSurface {
    type Error: std::error::Error + Send + Sync + 'static;

    fn size(&mut self) -> Result<crate::size::Size, Self::Error>;
    fn write_all(&mut self, bytes: &[u8]) -> Result<(), Self::Error>;
    fn flush(&mut self) -> Result<(), Self::Error>;

    /// Set the terminal window title using OSC 0.
    ///
    /// Control characters are stripped so a title template cannot inject
    /// terminal sequences. Backends without title support may override this.
    fn set_title(&mut self, title: &str) -> Result<(), Self::Error> {
        let title = title
            .chars()
            .filter(|character| !character.is_control())
            .collect::<String>();
        self.write_all(b"\x1b]0;")?;
        self.write_all(title.as_bytes())?;
        self.write_all(b"\x07")?;
        self.flush()
    }
}
