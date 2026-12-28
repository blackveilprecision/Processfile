use super::{Failed, unknown};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::Instant,
};

const MAX: u64 = 16 * 1024 * 1024;
static NEXT: AtomicU64 = AtomicU64::new(1);

pub struct Wire {
    child: Child,
    input: SyncSender<Value>,
    output: Receiver<Value>,
}

impl Drop for Wire {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Wire {
    pub fn start(command: &mut Command) -> Result<Self, Failed> {
        let mut child = command
            .arg("app-server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| unknown("spawn"))?;
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut stdin = child.stdin.take().unwrap();
        let (send, output) = mpsc::sync_channel(4);
        thread::spawn(move || {
            loop {
                let mut line = Vec::new();
                if stdout
                    .by_ref()
                    .take(MAX + 1)
                    .read_until(b'\n', &mut line)
                    .is_err()
                    || line.last() != Some(&b'\n')
                {
                    break;
                }
                let Ok(value) = serde_json::from_slice(&line) else {
                    break;
                };
                if send.send(value).is_err() {
                    break;
                }
            }
        });
        // A child that stops reading must not defeat the deadline.
        let (input, receive) = mpsc::sync_channel(16);
        thread::spawn(move || {
            for value in receive {
                if writeln!(stdin, "{value}").is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            input,
            output,
        })
    }
    pub fn send(&self, value: Value) -> Result<(), Failed> {
        self.input.try_send(value).map_err(|_| unknown("write"))
    }
    pub fn request(&self, method: &str, params: Value) -> Result<u64, Failed> {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        self.send(json!({"method":method,"id":id,"params":params}))?;
        Ok(id)
    }
    pub fn next(&self, end: Instant) -> Result<Option<Value>, Failed> {
        let Some(left) = end.checked_duration_since(Instant::now()) else {
            return Ok(None);
        };
        match self.output.recv_timeout(left) {
            Ok(v) if v.is_object() => Ok(Some(v)),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            _ => Err(unknown("invalid frame or closed pipe")),
        }
    }
    pub fn deny(&self, id: &Value, method: &str) -> Result<(), Failed> {
        let decision = match method {
            "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                "decline"
            }
            "execCommandApproval" | "applyPatchApproval" => "denied",
            _ => {
                return self.send(json!({"id":id,"error":{"code":-32601,"message":"unsupported"}}));
            }
        };
        self.send(json!({"id":id,"result":{"decision":decision}}))
    }
}
