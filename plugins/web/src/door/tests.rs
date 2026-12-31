use std::time::Duration;

use serde_json::json;

use super::*;
use crate::code::LASTS;
use crate::signed::tests::Key;

const HERE: &str = "http://localhost:5470";
const ELSEWHERE: &str = "http://localhost:5471";

struct Servo {
    _home: tempfile::TempDir,
    browsers: Browsers,
    codes: Codes,
    now: (Instant, SystemTime),
}

impl Servo {
    fn new() -> Self {
        let home = tempfile::tempdir().expect("a folder");
        let browsers = Browsers::open(home.path()).expect("a new one");
        let now = (Instant::now(), SystemTime::now());
        Self {
            _home: home,
            browsers,
            codes: Codes::default(),
            now,
        }
    }

    fn code(&self) -> String {
        self.codes.make(None, self.now.0).expect("random bytes")
    }

    fn hear(&self, door: Door, said: &str) -> Result<Browser, Refused> {
        let known = door.hear(said, &self.browsers, &self.codes, self.now, |_| false)?;
        assert_eq!(known.is_new, said.contains("sign-in"));
        Ok(known.browser)
    }

    /// What `key` says to sign in, as if it had been asked by `door` at `address`.
    fn sign_in(&self, door: &Door, address: &str, key: &Key, code: &str) -> String {
        let signature = key.sign(&Signed {
            servo: self.browsers.servo(),
            address,
            challenge: &door.challenge,
            does: Does::SignIn {
                code,
                key: key.public(),
            },
        });
        json!({
            "do": "sign-in", "code": code, "name": "Safari on iPhone",
            "key": base64::encode(key.public()), "signature": base64::encode(&signature),
        })
        .to_string()
    }

    fn connect(&self, door: &Door, servo: &str, address: &str, key: &Key, id: &str) -> String {
        let does = Does::Connect;
        let signature = key.sign(&Signed {
            servo,
            address,
            challenge: &door.challenge,
            does,
        });
        json!({ "do": "connect", "browser": id, "signature": base64::encode(&signature) })
            .to_string()
    }

    fn let_in(&self, key: &Key) -> Browser {
        let door = Door::new(HERE).expect("random bytes");
        let said = self.sign_in(&door, HERE, key, &self.code());
        self.hear(door, &said).expect("it has the code")
    }
}

fn door() -> Door {
    Door::new(HERE).expect("random bytes")
}

#[test]
fn a_browser_signs_in_once_and_is_known_after() {
    let (servo, key) = (Servo::new(), Key::new());
    let browser = servo.let_in(&key);
    assert_eq!(
        (browser.name.as_str(), browser.address.as_str()),
        ("Safari on iPhone", HERE)
    );
    for _ in 0..2 {
        let at = door();
        let said = servo.connect(&at, servo.browsers.servo(), HERE, &key, &browser.id);
        assert_eq!(servo.hear(at, &said).expect("it is known").id, browser.id);
    }
}

#[test]
fn a_code_lets_one_browser_in() {
    let (servo, code) = (Servo::new(), String::new());
    let refused = |servo: &Servo, code: &str| {
        let at = door();
        let said = servo.sign_in(&at, HERE, &Key::new(), code);
        servo.hear(at, &said).expect_err("no code")
    };
    assert_eq!(refused(&servo, &code), Refused::Code);
    assert_eq!(refused(&servo, "0000-0000-0000"), Refused::Code);
    let code = servo.code();
    let at = door();
    let said = servo.sign_in(&at, HERE, &Key::new(), &code);
    servo.hear(at, &said).expect("it has the code");
    assert_eq!(refused(&servo, &code), Refused::Code);

    let mut late = Servo::new();
    let code = late.code();
    late.now.0 += LASTS;
    assert_eq!(refused(&late, &code), Refused::Code);
}

#[test]
fn a_code_is_not_used_up_by_who_did_not_sign_with_it() {
    let (servo, key) = (Servo::new(), Key::new());
    let code = servo.code();
    // Passed on from a page at another address.
    let at = door();
    let said = servo.sign_in(&at, ELSEWHERE, &key, &code);
    assert_eq!(servo.hear(at, &said), Err(Refused::Code));
    // The key of one with the signature of another.
    let at = door();
    let mut said: serde_json::Value =
        serde_json::from_str(&servo.sign_in(&at, HERE, &key, &code)).expect("its own form");
    said["key"] = json!(base64::encode(Key::new().public()));
    assert_eq!(servo.hear(at, &said.to_string()), Err(Refused::Code));
    assert!(servo.browsers.list(servo.now.1).is_empty());

    let at = door();
    let said = servo.sign_in(&at, HERE, &key, &code);
    servo.hear(at, &said).expect("the code is still good");
}

#[test]
fn a_signature_opens_no_other_door() {
    let (servo, key) = (Servo::new(), Key::new());
    let Browser { id, .. } = servo.let_in(&key);
    let own = servo.browsers.servo();
    let refused = |at: Door, said: &str| {
        assert_eq!(servo.hear(at, said), Err(Refused::Browser), "{said}");
    };
    // Another connection's challenge, server, address, key, and browser.
    refused(door(), &servo.connect(&door(), own, HERE, &key, &id));
    let at = door();
    let said = servo.connect(&at, "another", HERE, &key, &id);
    refused(at, &said);
    let at = door();
    let said = servo.connect(&at, own, ELSEWHERE, &key, &id);
    refused(at, &said);
    let at = door();
    let said = servo.connect(&at, own, HERE, &Key::new(), &id);
    refused(at, &said);
    let at = door();
    let said = servo.connect(&at, own, HERE, &key, "nobody");
    refused(at, &said);
    // A key is good only where it signed in, even with a signature for that other place.
    let at = Door::new(ELSEWHERE).expect("random bytes");
    let said = servo.connect(&at, own, ELSEWHERE, &key, &id);
    refused(at, &said);
}

#[test]
fn a_browser_that_was_forgotten_stays_outside() {
    let (servo, key) = (Servo::new(), Key::new());
    let Browser { id, .. } = servo.let_in(&key);
    servo.browsers.forget(&id).expect("written");
    let at = door();
    let said = servo.connect(&at, servo.browsers.servo(), HERE, &key, &id);
    assert_eq!(servo.hear(at, &said), Err(Refused::Browser));

    let mut late = Servo::new();
    let Browser { id, .. } = late.let_in(&key);
    late.now.1 += Duration::from_secs(90 * 24 * 60 * 60);
    let at = door();
    let said = late.connect(&at, late.browsers.servo(), HERE, &key, &id);
    assert_eq!(late.hear(at, &said), Err(Refused::Browser));
}

#[test]
fn nothing_else_is_understood_at_the_door() {
    let servo = Servo::new();
    for said in [
        "",
        "{}",
        r#"{"jsonrpc":"2.0","id":1,"method":"hello","params":{}}"#,
        r#"{"do":"connect","browser":"b","signature":"=="}"#,
        r#"{"do":"connect","browser":"b","signature":"","more":1}"#,
        r#"{"do":"sign-in","code":"c","name":"n","key":"=","signature":""}"#,
        &format!(
            r#"{{"do":"connect","browser":"{}","signature":""}}"#,
            "b".repeat(SAID_MOST)
        ),
    ] {
        assert_eq!(servo.hear(door(), said), Err(Refused::Unreadable), "{said}");
    }
}

#[test]
fn what_is_said_at_the_door_has_these_forms() {
    let servo = Servo::new();
    let asked = serde_json::to_value(door().asks(&servo.browsers)).expect("plain values");
    assert_eq!(asked["servo"], servo.browsers.servo());
    assert_eq!(asked["challenge"].as_str().map(str::len), Some(43));
    let text = |answer| serde_json::to_string(&answer).expect("plain values");
    assert_eq!(
        text(Answer::Refused(Refused::Code)),
        r#"{"refused":"code"}"#
    );
    assert_eq!(
        text(Answer::Welcome {
            browser: "b".into()
        }),
        r#"{"welcome":{"browser":"b"}}"#
    );
}
