/// Minimal terminal sink used by the renderer.
///
/// The application owns terminal lifecycle (raw mode, alternate-screen
/// overlays); the renderer only writes frames and queries size.
pub trait Terminal {
    type Error: std::error::Error + Send + Sync + 'static;

    fn size(&mut self) -> Result<crate::terminal::Size, Self::Error>;
    fn write_all(&mut self, bytes: &[u8]) -> Result<(), Self::Error>;
    fn flush(&mut self) -> Result<(), Self::Error>;
}
