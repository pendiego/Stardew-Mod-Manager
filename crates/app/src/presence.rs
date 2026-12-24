//! Shows on the user's Discord profile what they are doing, through the pipe of the desktop client.

use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    process,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};

/// The app in Discord's developer portal. Not a secret.
const APPLICATION: &str = "1585684650842652674";

/// Sending the same again finds a Discord that was opened or restarted meanwhile.
const RESEND: Duration = Duration::from_secs(15);

const HANDSHAKE: u32 = 0;
const MESSAGE: u32 = 1;

/// Discord's own limit for a frame; bounds the allocation.
const MAX_SIZE: u32 = 1 << 16;

#[derive(Debug, Clone, PartialEq)]
pub struct Activity {
    pub doing: String,
    pub mods: String,
}

/// Takes what to show; `None` takes it off the profile.
pub fn start() -> Sender<Option<Activity>> {
    let (sender, changes) = mpsc::channel();
    thread::spawn(move || run(&changes));
    sender
}

fn run(changes: &Receiver<Option<Activity>>) {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let mut shown: Option<Activity> = None;
    let mut pipe = None;
    loop {
        let change = match shown {
            Some(_) => changes.recv_timeout(RESEND),
            None => changes.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match change {
            Ok(next) => shown = changes.try_iter().last().unwrap_or(next),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        // Discord takes it off the profile when the pipe closes.
        pipe = shown.as_ref().and_then(|activity| {
            let mut pipe = pipe.take().or_else(connect)?;
            exchange(&mut pipe, MESSAGE, &set_activity(activity, since)).ok()?;
            Some(pipe)
        });
    }
}

fn connect() -> Option<File> {
    (0..10).find_map(|i| {
        let mut pipe = OpenOptions::new().read(true).write(true).open(format!(r"\\.\pipe\discord-ipc-{i}")).ok()?;
        exchange(&mut pipe, HANDSHAKE, &json!({ "v": 1, "client_id": APPLICATION })).ok()?;
        Some(pipe)
    })
}

fn set_activity(activity: &Activity, since: u64) -> Value {
    let mut shown = json!({
        "details": activity.doing,
        "timestamps": { "start": since },
        "assets": { "large_image": "icon" },
    });
    if !activity.mods.is_empty() {
        shown["state"] = json!(activity.mods);
    }
    json!({ "cmd": "SET_ACTIVITY", "nonce": "activity", "args": { "pid": process::id(), "activity": shown } })
}

fn exchange(pipe: &mut (impl Read + Write), kind: u32, message: &Value) -> io::Result<()> {
    let body = message.to_string();
    // The pipe takes a message only in one write.
    pipe.write_all(&[&kind.to_le_bytes()[..], &(body.len() as u32).to_le_bytes(), body.as_bytes()].concat())?;

    let mut header = [0u32; 2];
    for value in &mut header {
        let mut bytes = [0; 4];
        pipe.read_exact(&mut bytes)?;
        *value = u32::from_le_bytes(bytes);
    }
    let [answer_kind, len] = header;
    if len > MAX_SIZE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut answer = vec![0; len as usize];
    pipe.read_exact(&mut answer)?;
    let answer: Value = serde_json::from_slice(&answer)?;
    let accepted = if kind == HANDSHAKE {
        answer["cmd"] == "DISPATCH" && answer["evt"] == "READY"
    } else {
        answer["cmd"] == message["cmd"] && answer["nonce"] == message["nonce"] && answer["evt"] != "ERROR"
    };
    if answer_kind != MESSAGE || !accepted {
        return Err(io::Error::other(answer.to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Discord {
        answers: io::Cursor<Vec<u8>>,
        writes: Vec<Vec<u8>>,
    }

    impl Read for Discord {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.answers.read(buffer)
        }
    }

    impl Write for Discord {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.writes.push(data.to_vec());
            Ok(data.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn frame(kind: u32, body: &str) -> Vec<u8> {
        [&kind.to_le_bytes()[..], &(body.len() as u32).to_le_bytes(), body.as_bytes()].concat()
    }

    fn send(kind: u32, message: &Value, answer: Vec<u8>) -> (bool, Vec<Vec<u8>>) {
        let mut discord = Discord { answers: io::Cursor::new(answer), writes: Vec::new() };
        (exchange(&mut discord, kind, message).is_ok(), discord.writes)
    }

    const READY: &str = r#"{"cmd":"DISPATCH","evt":"READY","nonce":null}"#;
    const SHOWN: &str = r#"{"cmd":"SET_ACTIVITY","evt":null,"nonce":"é"}"#;

    #[test]
    fn a_message_is_one_write_and_takes_only_its_own_answer() {
        let message = json!({ "cmd": "SET_ACTIVITY", "nonce": "é" });
        let (accepted, writes) = send(MESSAGE, &message, frame(MESSAGE, SHOWN));
        assert!(accepted);
        assert_eq!(writes, [frame(MESSAGE, &message.to_string())]);
        for answer in [
            READY,
            "{}",
            r#"{"cmd":"SET_ACTIVITY","evt":null,"nonce":"other"}"#,
            r#"{"cmd":"SET_ACTIVITY","evt":"ERROR","nonce":"é"}"#,
        ] {
            assert!(!send(MESSAGE, &message, frame(MESSAGE, answer)).0, "{answer}");
        }
        let whole = frame(MESSAGE, SHOWN);
        assert!(!send(MESSAGE, &message, whole[..whole.len() - 1].to_vec()).0, "truncated");
        let too_large = [MESSAGE.to_le_bytes(), u32::MAX.to_le_bytes()].concat();
        assert!(!send(MESSAGE, &message, too_large).0, "too large");
    }

    #[test]
    fn only_ready_ends_the_handshake() {
        let hello = json!({ "v": 1 });
        assert!(send(HANDSHAKE, &hello, frame(MESSAGE, READY)).0);
        for answer in [SHOWN, "{}"] {
            assert!(!send(HANDSHAKE, &hello, frame(MESSAGE, answer)).0, "{answer}");
        }
        assert!(!send(HANDSHAKE, &hello, frame(2, READY)).0, "a frame that closes the pipe");
    }

    #[test]
    #[ignore = "shows on the profile of the Discord that is open"]
    fn discord_takes_the_activity() {
        let activity = Activity { doing: "Looking for mods".into(), mods: "2 mods on".into() };
        exchange(&mut connect().unwrap(), MESSAGE, &set_activity(&activity, 7)).unwrap();
    }

    #[test]
    fn mods_are_left_out_when_there_are_none() {
        let state = |mods: &str| {
            let activity = Activity { doing: "Looking for mods".into(), mods: mods.into() };
            set_activity(&activity, 7)["args"]["activity"].get("state").cloned()
        };
        assert_eq!(state("2 mods on"), Some(json!("2 mods on")));
        assert_eq!(state(""), None);
    }
}
