use crate::process_guard::ProcessGuard;
use hanaloom_core::AppError;
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::Command,
    sync::mpsc,
    time::{Duration, Instant},
};

pub(crate) struct Exchange {
    requests: mpsc::SyncSender<Value>,
    responses: mpsc::Receiver<String>,
    deadline: Instant,
    failure: fn() -> AppError,
}

impl Exchange {
    pub fn send(&self, request: Value) -> Result<(), AppError> {
        if Instant::now() >= self.deadline {
            return Err((self.failure)());
        }
        self.requests
            .try_send(request)
            .map_err(|_| (self.failure)())
    }

    pub fn receive(&self, id: u32) -> Result<Value, AppError> {
        loop {
            if Instant::now() >= self.deadline {
                return Err((self.failure)());
            }
            let line = self
                .responses
                .recv_timeout(self.deadline.saturating_duration_since(Instant::now()))
                .map_err(|_| (self.failure)())?;
            let value: Value = serde_json::from_str(&line).map_err(|_| (self.failure)())?;
            if value["id"].as_u64() == Some(id.into()) {
                return Ok(value);
            }
        }
    }

    pub fn call(&self, request: Value, id: u32) -> Result<Value, AppError> {
        self.send(request)?;
        self.receive(id)
    }
}

pub(crate) fn run<T>(
    command: &mut Command,
    timeout: Duration,
    limit: u64,
    failure: fn() -> AppError,
    action: impl FnOnce(&Exchange) -> Result<T, AppError>,
) -> Result<T, AppError> {
    let mut child = command.spawn().map_err(|_| failure())?;
    let guard = match ProcessGuard::attach(&child) {
        Ok(guard) => guard,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    };
    let result = (|| {
        let mut input = child.stdin.take().ok_or_else(failure)?;
        let output = child.stdout.take().ok_or_else(failure)?;
        let (requests, write) = mpsc::sync_channel::<Value>(2);
        let (responses, read) = mpsc::sync_channel(8);
        // 单独写入 stdin，目标进程不读取时仍遵守宿主的总超时。
        std::thread::spawn(move || {
            for request in write {
                if writeln!(input, "{request}")
                    .and_then(|_| input.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
        std::thread::spawn(move || {
            let mut reader = BufReader::new(output);
            loop {
                let mut line = String::new();
                if reader.by_ref().take(limit).read_line(&mut line).is_err()
                    || !line.ends_with('\n')
                    || responses.send(line).is_err()
                {
                    break;
                }
            }
        });
        action(&Exchange {
            requests,
            responses: read,
            deadline: Instant::now() + timeout,
            failure,
        })
    })();
    drop(guard);
    let _ = child.kill();
    let _ = child.wait();
    result
}
