use std::fmt;

use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};

/// Incremental zlib decoder for MCCP streams.
#[derive(Debug)]
pub struct MccpDecoder {
    decompress: Decompress,
    finished: bool,
}

/// Incremental zlib encoder for MCCP3 client-to-server streams.
#[derive(Debug)]
pub struct MccpEncoder {
    compress: Compress,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MccpError(String);

impl fmt::Display for MccpError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for MccpError {}

impl MccpDecoder {
    pub fn new() -> Self {
        Self {
            decompress: Decompress::new(true),
            finished: false,
        }
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Decompress one or more bytes, appending plaintext to `out`.
    pub fn feed(&mut self, input: &[u8], out: &mut Vec<u8>) -> Result<(), MccpError> {
        if self.finished {
            return Err(MccpError("compressed stream already ended".to_owned()));
        }

        let mut remaining = input;
        let mut scratch = [0u8; 8192];
        while !remaining.is_empty() {
            let input_before = self.decompress.total_in();
            let output_before = self.decompress.total_out();
            let status = self
                .decompress
                .decompress(remaining, &mut scratch, FlushDecompress::None)
                .map_err(|error| MccpError(error.to_string()))?;
            let consumed = (self.decompress.total_in() - input_before) as usize;
            let produced = (self.decompress.total_out() - output_before) as usize;
            out.extend_from_slice(&scratch[..produced]);
            remaining = &remaining[consumed..];

            if status == Status::StreamEnd {
                self.finished = true;
                if !remaining.is_empty() {
                    return Err(MccpError(
                        "bytes remain after compressed stream end".to_owned(),
                    ));
                }
                break;
            }
            if consumed == 0 && produced == 0 {
                return Err(MccpError("compressed stream made no progress".to_owned()));
            }
        }
        Ok(())
    }
}

impl Default for MccpDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl MccpEncoder {
    pub fn new() -> Self {
        Self {
            compress: Compress::new(Compression::default(), true),
        }
    }

    /// Compress one or more bytes and flush the zlib stream for transmission.
    pub fn encode(&mut self, input: &[u8], out: &mut Vec<u8>) -> Result<(), MccpError> {
        self.write(input, FlushCompress::Sync, out)
    }

    /// Finish the zlib stream and append its trailer.
    pub fn finish(&mut self, out: &mut Vec<u8>) -> Result<(), MccpError> {
        loop {
            let before_in = self.compress.total_in();
            let before_out = self.compress.total_out();
            let mut scratch = [0u8; 8192];
            let status = self
                .compress
                .compress(&[], &mut scratch, FlushCompress::Finish)
                .map_err(|error| MccpError(error.to_string()))?;
            let consumed = (self.compress.total_in() - before_in) as usize;
            let produced = (self.compress.total_out() - before_out) as usize;
            out.extend_from_slice(&scratch[..produced]);
            if status == Status::StreamEnd {
                return Ok(());
            }
            if consumed == 0 && produced == 0 {
                return Err(MccpError("compressed stream made no progress".to_owned()));
            }
        }
    }

    fn write(
        &mut self,
        input: &[u8],
        flush: FlushCompress,
        out: &mut Vec<u8>,
    ) -> Result<(), MccpError> {
        let mut remaining = input;
        loop {
            let before_in = self.compress.total_in();
            let before_out = self.compress.total_out();
            let mut scratch = [0u8; 8192];
            let status = self
                .compress
                .compress(remaining, &mut scratch, flush)
                .map_err(|error| MccpError(error.to_string()))?;
            let consumed = (self.compress.total_in() - before_in) as usize;
            let produced = (self.compress.total_out() - before_out) as usize;
            out.extend_from_slice(&scratch[..produced]);
            remaining = &remaining[consumed..];
            if status == Status::StreamEnd {
                return Ok(());
            }
            if remaining.is_empty() {
                return Ok(());
            }
            if consumed == 0 && produced == 0 {
                return Err(MccpError("compressed stream made no progress".to_owned()));
            }
        }
    }
}

impl Default for MccpEncoder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::ZlibEncoder;

    use super::*;

    fn compress(input: &[u8]) -> Vec<u8> {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(input).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn decompresses_across_fragments() {
        let compressed = compress(b"hello from mccp\r\n");
        let mut decoder = MccpDecoder::new();
        let mut output = Vec::new();
        for byte in compressed {
            decoder.feed(&[byte], &mut output).unwrap();
        }
        assert_eq!(output, b"hello from mccp\r\n");
    }

    #[test]
    fn marks_finished_stream() {
        let compressed = compress(b"done");
        let mut decoder = MccpDecoder::new();
        let mut output = Vec::new();
        decoder.feed(&compressed, &mut output).unwrap();
        assert_eq!(output, b"done");
        assert!(decoder.is_finished());
        assert!(decoder.feed(&compressed, &mut output).is_err());
    }

    #[test]
    fn rejects_invalid_stream() {
        let mut decoder = MccpDecoder::new();
        let mut output = Vec::new();
        assert!(decoder.feed(b"not zlib", &mut output).is_err());
    }

    #[test]
    fn encoder_round_trips_through_decoder() {
        let mut encoder = MccpEncoder::new();
        let mut encoded = Vec::new();
        encoder
            .encode(b"hello from mccp3\r\n", &mut encoded)
            .unwrap();
        encoder.finish(&mut encoded).unwrap();

        let mut decoder = MccpDecoder::new();
        let mut decoded = Vec::new();
        decoder.feed(&encoded, &mut decoded).unwrap();
        assert_eq!(decoded, b"hello from mccp3\r\n");
    }
}
