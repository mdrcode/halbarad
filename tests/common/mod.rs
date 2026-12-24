#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::LazyLock;
use std::thread;

const MAX_BULK_LINES: usize = 100_000;

static ECHO_ENDPOINT: LazyLock<String> = LazyLock::new(|| start_server(Behavior::Echo));
static SILENT_ENDPOINT: LazyLock<String> = LazyLock::new(|| start_server(Behavior::Silent));
static PROMPT_ENDPOINT: LazyLock<String> = LazyLock::new(|| start_server(Behavior::Prompt));

#[derive(Clone, Copy)]
enum Behavior {
    Echo,
    Prompt,
    Silent,
}

enum TelnetState {
    Data,
    Iac,
    Negotiation,
    Subnegotiation,
    SubnegotiationIac,
}

pub fn echo_endpoint() -> &'static str {
    &ECHO_ENDPOINT
}

pub fn silent_endpoint() -> &'static str {
    &SILENT_ENDPOINT
}

pub fn prompt_endpoint() -> &'static str {
    &PROMPT_ENDPOINT
}

fn start_server(behavior: Behavior) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = listener.local_addr().unwrap().to_string();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else {
                break;
            };
            thread::spawn(move || serve_connection(stream, behavior));
        }
    });
    endpoint
}

fn serve_connection(mut socket: TcpStream, behavior: Behavior) {
    let mut line = Vec::new();
    let mut state = TelnetState::Data;
    let mut buffer = [0u8; 4096];

    loop {
        let read = match socket.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(read) => read,
        };
        for &byte in &buffer[..read] {
            match state {
                TelnetState::Data => {
                    if byte == 0xFF {
                        state = TelnetState::Iac;
                    } else if byte == b'\n' {
                        if line.last() == Some(&b'\r') {
                            line.pop();
                        }
                        let text = String::from_utf8_lossy(&line).into_owned();
                        line.clear();
                        let result = match behavior {
                            Behavior::Echo => handle_line(&mut socket, &text),
                            Behavior::Prompt => write_prompt_frame(&mut socket),
                            Behavior::Silent => write_frame(&mut socket, &[]),
                        };
                        if !result {
                            return;
                        }
                    } else {
                        line.push(byte);
                    }
                }
                TelnetState::Iac => match byte {
                    0xFF => {
                        line.push(0xFF);
                        state = TelnetState::Data;
                    }
                    0xFA => state = TelnetState::Subnegotiation,
                    0xF1..=0xFE => state = TelnetState::Negotiation,
                    _ => state = TelnetState::Data,
                },
                TelnetState::Negotiation => state = TelnetState::Data,
                TelnetState::Subnegotiation => {
                    if byte == 0xFF {
                        state = TelnetState::SubnegotiationIac;
                    }
                }
                TelnetState::SubnegotiationIac => {
                    state = if byte == 0xF0 {
                        TelnetState::Data
                    } else {
                        TelnetState::Subnegotiation
                    };
                }
            }
        }
    }
}

fn handle_line(socket: &mut TcpStream, line: &str) -> bool {
    let line = line.trim();
    if line == "stream" {
        return write_frame(
            socket,
            b"Hello from the test connection.\r\nPartial tail stays live.\r\n",
        );
    }
    if let Some(rest) = line.strip_prefix("stream ") {
        let response = match rest.trim().parse::<usize>() {
            Ok(requested) if requested > 0 => {
                let count = requested.min(MAX_BULK_LINES);
                let mut text = String::with_capacity(count * 32);
                for index in 0..count {
                    text.push_str(&format!("stream {index:05} | bulk scroll test\r\n",));
                }
                text.push_str(&format!(
                    "bulk stream: {count} lines{}\r\n",
                    if requested > count { " (capped)" } else { "" }
                ));
                text
            }
            _ => "usage: stream [count]\r\n".to_owned(),
        };
        return write_frame(socket, response.as_bytes());
    }
    let response = format!("echo: {line}\r\n");
    write_frame(socket, response.as_bytes())
}

fn write_frame(socket: &mut TcpStream, payload: &[u8]) -> bool {
    if socket.write_all(payload).is_err() {
        return false;
    }
    // IAC GA marks the server ready for the next input.
    socket.write_all(&[255, 249]).is_ok()
}

fn write_prompt_frame(socket: &mut TcpStream) -> bool {
    if socket.write_all(b"prompt> ").is_err() {
        return false;
    }
    // IAC GA flushes the partial line as a ServerPrompt event.
    socket.write_all(&[255, 249]).is_ok()
}
