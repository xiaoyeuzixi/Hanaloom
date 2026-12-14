use super::{ReadEvent, events::Format};
use serde::Deserialize;
use std::io::{self, BufRead};

#[derive(Deserialize)]
struct Envelope<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
}

// 一次只拼装一条 JSONL 事件。分配失败时交回错误，不能把半条事件交给解码器。
fn read_line(reader: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<()> {
    loop {
        let bytes = match reader.fill_buf() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if bytes.is_empty() {
            return Ok(());
        }
        let newline = bytes.iter().position(|b| *b == b'\n');
        let count = newline.map_or(bytes.len(), |i| i + 1);
        line.try_reserve(count)
            .map_err(|_| io::ErrorKind::OutOfMemory)?;
        line.extend_from_slice(&bytes[..count]);
        reader.consume(count);
        if newline.is_some() {
            return Ok(());
        }
    }
}

pub(super) fn read(
    mut reader: impl BufRead,
    format: Format,
    mut send: impl FnMut(ReadEvent) -> bool,
) {
    let mut line = Vec::new();
    loop {
        line.clear();
        if let Err(error) = read_line(&mut reader, &mut line) {
            send(ReadEvent::ReadFailed(error.kind()));
            return;
        }
        if line.is_empty() {
            send(ReadEvent::End);
            return;
        }
        // Pi 的 message_update 包含不断增长的重复快照。有效回复、用量、错误和工具步骤另有结束事件。
        if matches!(format, Format::Pi)
            && serde_json::from_slice::<Envelope>(&line).is_ok_and(|e| e.kind == "message_update")
        {
            continue;
        }
        if !send(ReadEvent::Line(std::mem::take(&mut line))) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_snapshots_do_not_consume_a_run_budget() {
        let update = format!(
            "{{\"message\":\"{}\",\"type\":\"message_update\"}}\n",
            "x".repeat(90_000)
        );
        let final_event = b"{\"type\":\"message_end\"}\n";
        let mut stream = update.repeat(96).into_bytes();
        stream.extend_from_slice(final_event);
        let mut events = Vec::new();
        read(&stream[..], Format::Pi, |e| {
            events.push(e);
            true
        });
        assert!(matches!(events.as_slice(),[ReadEvent::Line(s),ReadEvent::End] if s==final_event));
        let mut received = 0;
        read(&stream[..], Format::Native, |e| {
            if let ReadEvent::Line(_) = e {
                received += 1;
            }
            true
        });
        assert_eq!(received, 97);
    }

    #[test]
    fn a_large_event_and_unterminated_last_line_are_delivered_intact() {
        let large = format!(
            "{{\"type\":\"text\",\"text\":\"{}\"}}\n",
            "x".repeat(1 << 23)
        );
        let stream = format!("{large}{{\"type\":\"turn.completed\"}}");
        let mut events = Vec::new();
        read(io::BufReader::new(stream.as_bytes()), Format::Codex, |e| {
            events.push(e);
            true
        });
        assert!(matches!(
            events.as_slice(),
            [ReadEvent::Line(first), ReadEvent::Line(last), ReadEvent::End]
                if first == large.as_bytes() && last == br#"{"type":"turn.completed"}"#
        ));
    }
}
