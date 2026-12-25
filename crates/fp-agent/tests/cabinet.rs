//! Spec 015, AC2 and AC3: somebody at the cabinet takes a sign over.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use caudalis_fp_agent::cabinet::{Asked, Cabinet, ask, command};
use caudalis_fp_agent::host::{FieldConfig, start};
use caudalis_fp_agent::{
    ControllerRejection, Detectors, Program, Reading, SignDriver, StateStore, read_config,
};
use caudalis_host::{Clock, SystemClock};
use caudalis_proto::cabinet::{Answer, Question};
use caudalis_proto::field::output_value::Value;
use caudalis_proto::field::{CommandAction, OutputValue, SourceClass};
use caudalis_proto::{DeviceId, Message, Timestamp};

/// The signs of the cabinet. One refuses the text "NO".
#[derive(Clone, Default)]
struct Signs(Arc<Mutex<BTreeMap<DeviceId, OutputValue>>>);

impl SignDriver for Signs {
    fn show(&mut self, device: &DeviceId, value: &OutputValue) -> Result<(), ControllerRejection> {
        if value.value == Some(Value::Text("NO".into())) {
            return Err(ControllerRejection::Refused("too short".into()));
        }
        let mut signs = self.0.lock().unwrap();
        signs.insert(device.clone(), value.clone());
        Ok(())
    }

    fn healthy(&self, _: &DeviceId) -> bool {
        true
    }
}

struct Nothing;

impl Detectors for Nothing {
    fn read(&mut self, _: &DeviceId) -> Option<Reading> {
        None
    }
}

fn program(directory: &Path) -> Program {
    let text = format!(
        "field-processor f\nstate {0}/state\ncabinet-bus c:1\nno-tls\nsite a 127.0.0.1:1\n\
         cabinet-socket {0}/cabinet\ndevice s speed 100\ndevice m message \"\"\n\
         device l lane open\ndriver d s m l\n",
        directory.display()
    );
    read_config(&text).unwrap()
}

/// Runs the agent for as long as somebody does something at the cabinet.
fn with_agent(program: &Program, signs: &Signs, act: impl AsyncFnOnce()) {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock::new().unwrap());
    let config: FieldConfig = program.field.clone();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (handle, runner) = start(config, signs.clone(), Box::new(Nothing), clock).unwrap();
        let cabinet = Cabinet::open(&program.cabinet).unwrap();
        tokio::select! {
            () = runner.run() => panic!("the agent stopped"),
            () = cabinet.run(&handle) => panic!("nobody listens any more"),
            () = act() => {}
        }
    });
}

/// A directory with the state of a field processor that has run before.
fn directory() -> PathBuf {
    let name = format!("caudalis-cabinet-{}", caudalis_host::random());
    let path = std::env::temp_dir().join(name);
    std::fs::create_dir(&path).unwrap();
    let mut state = caudalis_fp_agent::StateFile(path.join("state"));
    state.save(common::settled(&["s", "m", "l"])).unwrap();
    path
}

#[test]
fn inv_10_15_somebody_at_the_cabinet_takes_a_sign_over() {
    let directory = directory();
    let program = program(&directory);
    let signs = Signs::default();
    let showing = |sign: &str| signs.0.lock().unwrap()[sign].clone();
    let set = |sign: &str, word: &str| Asked::Set(sign.into(), word.into());
    let asks = async |asked: Asked| ask(&program, "kim".into(), asked).await;
    with_agent(&program, &signs, async || {
        let all = asks(Asked::Look).await.unwrap();
        assert_eq!(all, "0 sites can be reached\nl: open\nm: \"\"\ns: 100\n");
        let done = asks(set("s", "50")).await.unwrap();
        assert!(done.contains("s: 50, local maintenance 50\n"), "{done}");
        asks(set("l", "closed")).await.unwrap();
        for (sign, word, why) in [
            ("s", "fast", "not a speed"),
            ("l", "shut", "a lane is"),
            ("x", "50", "no sign x"),
        ] {
            let refused = asks(set(sign, word)).await.unwrap_err();
            assert!(refused.contains(why), "{refused}");
        }
        // The sign keeps what it shows, and the centre keeps the sign.
        let refused = asks(set("m", "NO")).await.unwrap_err();
        assert!(refused.contains("too short"), "{refused}");
        assert!(
            refused.contains("nothing has changed") && !refused.contains("\"NO\""),
            "{refused}"
        );
        asks(set("m", "WORK")).await.unwrap();
    });
    assert_eq!(showing("s"), Value::SpeedKmh(50).into());

    // The program starts again.
    signs.0.lock().unwrap().clear();
    with_agent(&program, &signs, async || {
        let all = asks(Asked::Look).await.unwrap();
        assert!(
            all.contains("m: \"WORK\", local maintenance \"WORK\""),
            "{all}"
        );
        assert_eq!(showing("s"), Value::SpeedKmh(50).into());
        asks(Asked::Release("s".into())).await.unwrap();
        assert_eq!(showing("s"), Value::SpeedKmh(100).into());
    });
    // Nobody is there.
    let runtime = tokio::runtime::Builder::new_current_thread();
    let runtime = { runtime }.enable_all().build().unwrap();
    let nobody = runtime.block_on(asks(Asked::Look)).unwrap_err();
    assert!(nobody.contains("Is the agent running?"), "{nobody}");
    std::fs::remove_dir_all(directory).unwrap();
}

/// What the centre says waits below.
#[test]
fn inv_10_the_centre_does_not_take_it_back() {
    let directory = directory();
    let program = program(&directory);
    let clock: Arc<dyn Clock> = Arc::new(SystemClock::new().unwrap());
    let signs = Signs::default();
    let runtime = tokio::runtime::Builder::new_current_thread();
    let runtime = { runtime }.enable_all().build().unwrap();
    let config = program.field.clone();
    let (handle, runner) = start(config, signs.clone(), Box::new(Nothing), clock).unwrap();
    let act = async {
        let command = caudalis_proto::field::Command {
            device_id: "s".into(),
            epoch: Some(1),
            sequence: Some(1),
            expires_at_ms: Some(10_000),
            source_class: Some(SourceClass::Operator.into()),
            value: Some(Value::SpeedKmh(80).into()),
            action: CommandAction::Set.into(),
            plan: None,
        };
        let set = |word: &str| Asked::Set("s".into(), word.into());
        ask(&program, String::new(), set("50")).await.unwrap();
        let apply = move |agent: &mut caudalis_fp_agent::Agent<_, _>, _| {
            agent.on_command(Timestamp::from_millis(0), &command)
        };
        handle.ask(apply).await.unwrap();
        let all = ask(&program, String::new(), Asked::Look).await.unwrap();
        let expected = "s: 50, local maintenance 50, operator 80\n";
        assert!(all.contains(expected), "{all}");
        let release = Asked::Release("s".into());
        let all = ask(&program, String::new(), release).await.unwrap();
        assert!(all.contains("s: 80, operator 80\n"), "{all}");
    };
    runtime.block_on(async {
        let cabinet = Cabinet::open(&program.cabinet).unwrap();
        tokio::select! {
            () = runner.run() => panic!("the agent stopped"),
            () = cabinet.run(&handle) => panic!("nobody listens any more"),
            () = act => {}
        }
    });
    std::fs::remove_dir_all(directory).unwrap();
}

/// AC3.
#[test]
fn nothing_that_is_sent_stops_it() {
    let directory = directory();
    let program = program(&directory);
    let signs = Signs::default();
    with_agent(&program, &signs, async || {
        let mode = std::fs::metadata(&program.cabinet)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let send = |bytes: Vec<u8>, whole: bool| {
            let path = program.cabinet.clone();
            tokio::task::spawn_blocking(move || {
                let mut stream = UnixStream::connect(path).unwrap();
                // It may hang up before it has read everything.
                let _ = stream.write_all(&bytes);
                if whole {
                    stream.shutdown(std::net::Shutdown::Write).unwrap();
                }
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut answer = Vec::new();
                let _ = stream.read_to_end(&mut answer);
                answer
            })
        };
        assert_eq!(send(vec![0xff; 100], true).await.unwrap(), b"");
        assert_eq!(send(vec![0xff; 3 << 20], true).await.unwrap(), b"");
        // Somebody who never finishes keeps the others waiting for 2 s only.
        assert_eq!(send(vec![1], false).await.unwrap(), b"");
        // From a later release.
        let unknown = Question::default().encode_to_vec();
        let answer = send(unknown, true).await.unwrap();
        let answer = Answer::decode(&*answer).unwrap();
        assert!(answer.error.contains("does not know"), "{}", answer.error);
        let all = ask(&program, String::new(), Asked::Look).await.unwrap();
        assert!(all.contains("s: 100\n"), "{all}");
    });
    // Another file at that place is not ours to remove.
    std::fs::remove_file(&program.cabinet).unwrap();
    std::fs::write(&program.cabinet, "x").unwrap();
    assert!(Cabinet::open(&program.cabinet).is_err());
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn what_people_type_is_understood() {
    let file = || "f".to_owned();
    let release = Asked::Release("s".into());
    let text = |text: &str| Asked::Set("s".into(), text.into());
    assert_eq!(command(&["signs", "f"]), Some(Ok((file(), Asked::Look))));
    let understood = |words: &[&str]| command(words).unwrap().unwrap();
    assert_eq!(
        understood(&["maintain", "f", "s", "release"]),
        (file(), release)
    );
    let as_text = understood(&["maintain", "f", "s", "text", "release"]);
    assert_eq!(as_text, (file(), text("release")));
    assert_eq!(
        understood(&["maintain", "f", "s", "50"]),
        (file(), text("50"))
    );
    for wrong in [&["signs"][..], &["maintain", "f"], &["maintain", "f", "s"]] {
        assert!(command(wrong).unwrap().is_err());
    }
    for other in [&[][..], &["fp-agent.conf"], &["health", "x"]] {
        assert_eq!(command(other), None);
    }
}
