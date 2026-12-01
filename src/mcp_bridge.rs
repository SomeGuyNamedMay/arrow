//! `arrow mcp-bridge`: carries MCP messages between a program like Claude
//! Code and a plugin, which, being sandboxed, can't open a socket itself.
//!
//! An MCP server that runs over stdio is a program its client starts. Here
//! the server is really a plugin, so the bridge comes in two halves:
//!
//! ```text
//! plugin ⇄ (stdio) ⇄ arrow mcp-bridge serve ⇄ (TCP, localhost) ⇄ arrow mcp-bridge connect ⇄ (stdio) ⇄ claude
//! ```
//!
//! 1. The plugin starts `arrow mcp-bridge serve` (the `process` interface
//!    calls Arrow's own executable `arrow`). It listens on a free port on
//!    127.0.0.1, writes an MCP config naming the `connect` half to a
//!    temporary file, and prints one JSON line:
//!    `{"port": 51234, "config": "C:\\…\\arrow-mcp-51234.json"}`.
//! 2. The plugin starts the client with that config (`claude --mcp-config
//!    <file>`), and the client starts `arrow mcp-bridge connect <port>
//!    <token>`.
//! 3. Each half then copies lines both ways. MCP over stdio is one JSON-RPC
//!    message per line, so the plugin reads requests from `serve`'s stdout
//!    and writes its answers to its stdin.
//!
//! The token, random and only in the config file, keeps other programs on
//! the machine from connecting to the port. `serve` takes one connection at
//! a time (a client that restarts its server reconnects), and ends when its
//! stdin closes, that is when the plugin stops it.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Run `arrow mcp-bridge <args>`, returning the process's exit code.
pub fn run(args: &[String]) -> i32 {
    let result = match args {
        [mode] if mode == "serve" => serve(),
        [mode, port, token] if mode == "connect" => connect(port, token),
        _ => Err("usage: arrow mcp-bridge serve | arrow mcp-bridge connect <port> <token>".to_string()),
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("arrow mcp-bridge: {error}");
            1
        }
    }
}

fn serve() -> Result<(), String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("can't listen: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let token = token();
    let exe = std::env::current_exe().map_err(|e| format!("can't find Arrow's executable: {e}"))?;
    let config = std::env::temp_dir().join(format!("arrow-mcp-{port}.json"));
    let server = serde_like_json::object(&[
        ("type", serde_like_json::string("stdio")),
        ("command", serde_like_json::string(&exe.to_string_lossy())),
        (
            "args",
            serde_like_json::array(&["mcp-bridge", "connect", &port.to_string(), &token]),
        ),
    ]);
    let contents = format!("{{\"mcpServers\":{{\"arrow\":{server}}}}}");
    std::fs::write(&config, contents).map_err(|e| format!("can't write {}: {e}", config.display()))?;
    let _cleanup = RemoveOnDrop(config.clone());

    // The one line the plugin waits for.
    {
        let mut stdout = std::io::stdout().lock();
        let line = serde_like_json::object(&[
            ("port", port.to_string()),
            ("config", serde_like_json::string(&config.to_string_lossy())),
        ]);
        writeln!(stdout, "{line}").and_then(|()| stdout.flush()).map_err(|e| e.to_string())?;
    }

    // The client's connection, for the plugin's answers to go to.
    let current: Arc<Mutex<Option<TcpStream>>> = Arc::default();
    let accepting = Arc::clone(&current);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let Ok(reader) = stream.try_clone() else {
                continue;
            };
            let mut reader = BufReader::new(reader);
            let mut first = String::new();
            if reader.read_line(&mut first).is_err() || first.trim_end() != token {
                let _ = stream.shutdown(Shutdown::Both);
                continue;
            }
            if let Ok(mut current) = accepting.lock() {
                if let Some(old) = current.replace(stream) {
                    let _ = old.shutdown(Shutdown::Both);
                }
            }
            // Client → plugin, until the client goes.
            let stdout = std::io::stdout();
            for line in reader.lines() {
                let Ok(line) = line else {
                    break;
                };
                let mut out = stdout.lock();
                if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
                    return;
                }
            }
        }
    });

    // Plugin → client, until the plugin closes our stdin.
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else {
            break;
        };
        if let Ok(mut current) = current.lock()
            && let Some(stream) = current.as_mut()
            && writeln!(stream, "{line}").is_err()
        {
            *current = None;
        }
    }
    Ok(())
}

fn connect(port: &str, token: &str) -> Result<(), String> {
    let port: u16 = port.parse().map_err(|_| format!("`{port}` isn't a port"))?;
    let mut stream = TcpStream::connect(("127.0.0.1", port)).map_err(|e| format!("can't connect to Arrow: {e}"))?;
    writeln!(stream, "{token}").map_err(|e| e.to_string())?;
    let mut writer = stream.try_clone().map_err(|e| e.to_string())?;

    // Arrow → client.
    std::thread::spawn(move || {
        let stdout = std::io::stdout();
        for line in BufReader::new(stream).lines() {
            let Ok(line) = line else {
                break;
            };
            let mut out = stdout.lock();
            if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
                break;
            }
        }
        // Arrow went away: so does this server.
        std::process::exit(0);
    });
    // Client → Arrow.
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else {
            break;
        };
        if writeln!(writer, "{line}").is_err() {
            break;
        }
    }
    let _ = writer.shutdown(Shutdown::Both);
    Ok(())
}

/// 128 random bits, as hex. The standard library seeds each `RandomState`
/// from the system's random source, which is all this needs.
fn token() -> String {
    let mut token = String::new();
    for _ in 0..2 {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(std::process::id().into());
        token.push_str(&format!("{:016x}", hasher.finish()));
    }
    token
}

/// Deletes the config file when `serve` ends.
struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Just enough JSON writing for the two small objects above, so the host
/// needn't depend on a JSON library.
mod serde_like_json {
    /// A JSON string literal.
    pub fn string(text: &str) -> String {
        let mut out = String::from('"');
        for c in text.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }

    /// An array of strings.
    pub fn array(items: &[&str]) -> String {
        let items: Vec<String> = items.iter().map(|item| string(item)).collect();
        format!("[{}]", items.join(","))
    }

    /// An object from already-written values.
    pub fn object(fields: &[(&str, String)]) -> String {
        let fields: Vec<String> = fields.iter().map(|(key, value)| format!("{}:{value}", string(key))).collect();
        format!("{{{}}}", fields.join(","))
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn strings_are_escaped() {
            assert_eq!(super::string("C:\\a \"b\"\n"), r#""C:\\a \"b\"\n""#);
            assert_eq!(super::object(&[("n", "1".into())]), r#"{"n":1}"#);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connections_need_the_token() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert_ne!(token(), token(), "tokens are random");
        // `connect` sends the token first; anything else is turned away by
        // `serve`'s check, which compares the first line.
        let client = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            writeln!(stream, "secret").unwrap();
        });
        let (stream, _) = listener.accept().unwrap();
        let mut first = String::new();
        BufReader::new(stream).read_line(&mut first).unwrap();
        assert_eq!(first.trim_end(), "secret");
        client.join().unwrap();
    }
}
