use super::{Failed, unknown};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const MAX: u64 = 16 * 1024 * 1024;
/// Messages that the writer has not yet handed to the child.
const PENDING: usize = 1024;
/// How long `kill` waits for the writer.
const WRITER: Duration = Duration::from_millis(200);
static NEXT: AtomicU64 = AtomicU64::new(1);

pub struct Wire {
    child: Child,
    input: Option<Sender<Value>>,
    pending: Arc<AtomicUsize>,
    writer: Option<JoinHandle<()>>,
    output: Receiver<Value>,
}

impl Drop for Wire {
    fn drop(&mut self) {
        self.kill();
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
        // A child that stops reading must not defeat the deadline: only this thread blocks, and killing the child
        // ends its write.
        let (input, receive) = mpsc::channel::<Value>();
        let pending = Arc::new(AtomicUsize::new(0));
        let written = pending.clone();
        let writer = thread::spawn(move || {
            for value in receive {
                if writeln!(stdin, "{value}").is_err() {
                    break;
                }
                written.fetch_sub(1, Ordering::Relaxed);
            }
        });
        Ok(Self {
            child,
            input: Some(input),
            pending,
            writer: Some(writer),
            output,
        })
    }
    /// Ends the child, then waits a bounded time for the writer. A process that the child started may still hold
    /// its stdin, so that a blocked write does not end: the writer is then left to end with that process.
    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.input = None;
        if let Some(writer) = self.writer.take() {
            let end = Instant::now() + WRITER;
            while !writer.is_finished() && Instant::now() < end {
                thread::sleep(Duration::from_millis(1))
            }
            if writer.is_finished() {
                let _ = writer.join();
            }
        }
    }
    pub fn send(&self, value: Value) -> Result<(), Failed> {
        if self.pending.fetch_add(1, Ordering::Relaxed) >= PENDING {
            return Err(unknown(
                "the provider sent more requests than it read answers",
            ));
        }
        self.input
            .as_ref()
            .ok_or(unknown("write"))?
            .send(value)
            .map_err(|_| unknown("write"))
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
