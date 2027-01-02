//! Every example of the guides to agents in other languages than Rust, and of the READMEs of their
//! packages, word for word as they are there, on the real `servo` with a model that is scripted.

#![cfg(unix)]

use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use servo_agent_e2e::common::agents::{messages, runs, says};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::Reply;

/// One example of a guide, by the heading that it is below.
struct Example {
    heading: &'static str,
    /// What the reader has before it.
    before: &'static str,
    /// What the test does with what the example made.
    after: &'static str,
    replies: fn() -> Vec<Reply>,
    /// What it has to print, and what the model has to read last, in parts.
    prints: &'static [&'static str],
    reads: &'static [&'static str],
}

/// The examples of `guide` in `language`, each with the last heading before it.
fn examples_of(guide: &Path, language: &str) -> Vec<(String, String)> {
    let guide = std::fs::read_to_string(guide).expect("the guide");
    let (mut heading, mut examples, mut code) = (String::new(), Vec::new(), None::<String>);
    let mut is_other = false;
    for line in guide.lines() {
        if let Some(fence) = line.trim_start().strip_prefix("```") {
            if let Some(code) = code.take() {
                examples.push((heading.clone(), code));
            } else if fence == language {
                code = Some(String::new());
            } else {
                is_other = !is_other;
            }
        } else if let Some(code) = &mut code {
            code.push_str(line);
            code.push('\n');
        } else if let (false, Some(words)) = (is_other, line.strip_prefix('#')) {
            heading = words.trim_start_matches('#').trim().to_owned();
        }
    }
    examples
}

fn succeeds(what: &str, output: &Output) -> String {
    let printed = String::from_utf8_lossy(&output.stdout).into_owned();
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{what}: {printed}\n{log}");
    printed
}

/// Run each of `examples` with `command`, in a folder that has it as `file`.
fn run_all(
    found: &[(String, String)],
    examples: &[Example],
    place: &Path,
    extension: &str,
    command: &dyn Fn(&Path) -> Command,
) {
    for (at, ((_, _), example)) in found.iter().zip(examples).enumerate() {
        let mock = Mock::start((example.replies)());
        let output = command(&place.join(format!("example-{at}.{extension}")))
            .current_dir(place)
            .env("SERVO", harness::binary("servo"))
            .env("SERVO_MODELS_DEV_URL", "")
            .env("MODEL", mock.base_url())
            .output()
            .expect("it runs");
        let printed = succeeds(example.heading, &output);
        for part in example.prints {
            assert!(printed.contains(part), "{}: {printed}", example.heading);
        }
        let read = mock.requests().iter().map(last).collect::<Vec<_>>();
        for part in example.reads {
            assert!(
                read.iter().any(|it| it.contains(part)),
                "{}: {part}: {read:?}",
                example.heading
            );
        }
    }
}

fn last(request: &Value) -> String {
    messages(request).last().expect("one").to_string()
}

/// Write each of `found` to `place`, between what its example has before and after it.
fn write_all(found: &[(String, String)], examples: &[Example], place: &Path, extension: &str) {
    let headings: Vec<_> = found.iter().map(|(heading, _)| heading.as_str()).collect();
    let wanted: Vec<_> = examples.iter().map(|example| example.heading).collect();
    assert_eq!(headings, wanted, "each example is tested here");
    for (at, ((_, code), example)) in found.iter().zip(examples).enumerate() {
        let text = format!("{}\n{code}\n{}\n", example.before, example.after);
        std::fs::write(place.join(format!("example-{at}.{extension}")), text).expect("written");
    }
}

const SHOP: &str = "import { shop } from \"servo-agent-sdk\"; const agent = shop();";

fn in_typescript() -> Vec<Example> {
    vec![
        Example {
            heading: "Ask a question",
            before: "",
            after: "",
            replies: || vec![says("Every 200 km.")],
            prints: &["Every 200 km."],
            reads: &["oil my chain"],
        },
        Example {
            heading: "Ask a question",
            before: SHOP,
            after: "console.log(result.output);",
            replies: || vec![says("28 x 1.75"), says("Studded ones.")],
            prints: &["Studded ones."],
            reads: &["And for winter?"],
        },
        Example {
            heading: "Give it something to do",
            before: SHOP,
            after: "await open.run('When are you open?');",
            replies: || {
                vec![
                    runs("opening-hours --day monday"),
                    runs("opening-hours --day sunday"),
                    runs("opening-hours --help"),
                    says("Until 6 pm."),
                ]
            },
            prints: &[],
            reads: &[
                "9 am to 6 pm",
                "the shop is closed on sundays",
                "The day, such as `monday`.",
            ],
        },
        Example {
            heading: "Take the user from the session",
            before: "const signedIn = { id: 7 };
                     const orders = { find: async (id: string, customer: number) =>
                       id === 'A-1001' && customer === 7 ? { status: 'on its way' } : undefined };",
            after: "await agent.run('And mine?', { context: { id: 8 } }); console.log(result.output);",
            replies: || {
                vec![
                    runs("find-order --id A-1001"),
                    says("On its way."),
                    runs("find-order --id A-1001"),
                    says("There is none."),
                ]
            },
            prints: &["On its way."],
            reads: &["on its way", "this customer has no such order"],
        },
        Example {
            heading: "Ask before a call",
            before: "import { shop } from \"servo-agent-sdk\"; const agent = shop();
                     const cancel = (id: string) => `${id} is canceled`;
                     const confirm = async (line: string) => line.includes('A-1001');",
            after: "await careful.run('Cancel both.');",
            replies: || {
                vec![
                    runs("cancel-order --id A-1001"),
                    runs("cancel-order --id A-1002"),
                    says("Done."),
                ]
            },
            prints: &[],
            reads: &["A-1001 is canceled", "the customer said no"],
        },
        Example {
            heading: "Run it in a container",
            before: SHOP,
            after: "await contained.run('Say something.');",
            replies: || vec![runs("echo from the shell"), says("Done.")],
            prints: &[],
            reads: &["from the shell"],
        },
        Example {
            heading: "Add tools of Servo",
            before: "import { shop } from \"servo-agent-sdk\"; const agent = shop();
                     const customerId = '7';",
            after: "const session = await forCustomer.session();
                    await session.run('What can you do?');
                    await session.close();
                    await (await forCustomer.resume(session.id)).run('And now?');",
            replies: || {
                vec![
                    runs("memory --help; fetch --help; fetch https://example.org"),
                    says("Done."),
                    says("Again."),
                ]
            },
            prints: &[],
            reads: &["memory save", "example.org", "And now?"],
        },
        Example {
            heading: "Hand tasks to another agent",
            before: SHOP,
            after: "await support.run('What can you do?');",
            replies: || vec![runs("agent start --help"), says("Done.")],
            prints: &[],
            reads: &["agent start"],
        },
        Example {
            heading: "See and change what it does",
            before: SHOP,
            after: "await watched.run('Show the card.');",
            replies: || vec![runs("echo card-number 4000"), says("Done.")],
            prints: &["echo card-number 4000", "2 requests"],
            reads: &["had a card number in it"],
        },
        Example {
            heading: "Get an answer your code can use",
            before: "import { shop } from \"servo-agent-sdk\"; const session = await shop().session();",
            after: "",
            replies: || vec![says(r#"{"urgent": true, "summary": "The brakes fail."}"#)],
            prints: &["Call them: The brakes fail."],
            reads: &[],
        },
        Example {
            heading: "Get an answer your code can use",
            before: "import { shop } from \"servo-agent-sdk\"; const session = await shop().session();",
            after: "console.log(result.usage.requests);",
            replies: || vec![says("It is on its way.")],
            prints: &["It is on its way.1"],
            reads: &[],
        },
        Example {
            heading: "Limit what it spends",
            before: SHOP,
            after: "await limited.run('Go on.').catch((error) => console.log(error.name));",
            replies: || (0..30).map(|_| runs("true")).collect(),
            prints: &["LimitError"],
            reads: &[],
        },
    ]
}

fn in_typescript_readme() -> Vec<Example> {
    vec![
        Example {
            heading: "Your first agent",
            before: "",
            after: "",
            replies: || vec![runs("opening-hours --day monday"), says("Until 6 pm.")],
            prints: &["Until 6 pm."],
            reads: &["9 am to 6 pm"],
        },
        Example {
            heading: "Hold a conversation",
            before: SHOP,
            after: "",
            replies: || vec![says("28 x 1.75"), says("Studded ones.")],
            prints: &["Studded ones."],
            reads: &["And for winter?"],
        },
        Example {
            heading: "Get a typed answer",
            before: SHOP,
            after: "",
            replies: || vec![says(r#"{"urgent": true, "summary": "The brakes fail."}"#)],
            prints: &["Call them: The brakes fail."],
            reads: &[],
        },
    ]
}

const PY_SHOP: &str = "agent = shop()";

fn in_python() -> Vec<Example> {
    vec![
        Example {
            heading: "Ask a question",
            before: "",
            after: "",
            replies: || vec![says("Every 200 km.")],
            prints: &["Every 200 km."],
            reads: &["oil my chain"],
        },
        Example {
            heading: "Ask a question",
            before: PY_SHOP,
            after: "print(result.output)",
            replies: || vec![says("28 x 1.75"), says("Studded ones.")],
            prints: &["Studded ones."],
            reads: &["And for winter?"],
        },
        Example {
            heading: "Give it something to do",
            before: PY_SHOP,
            after: "await open_agent.run('When are you open?')",
            replies: || {
                vec![
                    runs("opening-hours --day monday"),
                    runs("opening-hours --day sunday"),
                    runs("opening-hours --help"),
                    says("Until 6 pm."),
                ]
            },
            prints: &[],
            reads: &[
                "9 am to 6 pm",
                "the shop is closed on sundays",
                "The day, such as `monday`.",
            ],
        },
        Example {
            heading: "Take the user from the session",
            before: "from dataclasses import dataclass
@dataclass
class Customer: id: int
@dataclass
class Order: status: str
class orders:
    async def find(id, customer):
        return Order('on its way') if (id, customer) == ('A-1001', 7) else None
signed_in = Customer(7)",
            after: "await agent.run('And mine?', context=Customer(8)); print(result.output)",
            replies: || {
                vec![
                    runs("find-order --id A-1001"),
                    says("On its way."),
                    runs("find-order --id A-1001"),
                    says("There is none."),
                ]
            },
            prints: &["On its way."],
            reads: &["on its way", "this customer has no such order"],
        },
        Example {
            heading: "Ask before a call",
            before: "agent = shop()
def cancel(id): return f'{id} is canceled'
async def confirm(line): return 'A-1001' in line",
            after: "await careful.run('Cancel both.')",
            replies: || {
                vec![
                    runs("cancel-order --id A-1001"),
                    runs("cancel-order --id A-1002"),
                    says("Done."),
                ]
            },
            prints: &[],
            reads: &["A-1001 is canceled", "the customer said no"],
        },
        Example {
            heading: "Run it in a container",
            before: PY_SHOP,
            after: "await contained.run('Say something.')",
            replies: || vec![runs("echo from the shell"), says("Done.")],
            prints: &[],
            reads: &["from the shell"],
        },
        Example {
            heading: "Add tools of Servo",
            before: "agent = shop(); customer_id = '7'",
            after: "
async with for_customer.session() as session: await session.run('What can you do?')
await support.close()
async with for_customer.resume(session.id) as session: await session.run('And now?')",
            replies: || {
                vec![
                    runs("memory --help; fetch --help; fetch https://example.org"),
                    says("Done."),
                    says("Again."),
                ]
            },
            prints: &[],
            reads: &["memory save", "example.org", "And now?"],
        },
        Example {
            heading: "Hand tasks to another agent",
            before: PY_SHOP,
            after: "await support.run('What can you do?')",
            replies: || vec![runs("agent start --help"), says("Done.")],
            prints: &[],
            reads: &["agent start"],
        },
        Example {
            heading: "See and change what it does",
            before: PY_SHOP,
            after: "await watched.run('Show the card.')",
            replies: || vec![runs("echo card-number 4000"), says("Done.")],
            prints: &["echo card-number 4000", "2 requests"],
            reads: &["had a card number in it"],
        },
        Example {
            heading: "Get an answer your code can use",
            before: "session = await shop().session()",
            after: "",
            replies: || vec![says(r#"{"urgent": true, "summary": "The brakes fail."}"#)],
            prints: &["Call them: The brakes fail."],
            reads: &[],
        },
        Example {
            heading: "Get an answer your code can use",
            before: "session = await shop().session()",
            after: "print(result.usage.requests)",
            replies: || vec![says("It is on its way.")],
            prints: &["It is on its way.1"],
            reads: &[],
        },
        Example {
            heading: "Limit what it spends",
            before: PY_SHOP,
            after: "
try: await limited.run('Go on.')
except Exception as error: print(type(error).__name__)",
            replies: || (0..30).map(|_| runs("true")).collect(),
            prints: &["LimitError"],
            reads: &[],
        },
    ]
}

fn in_python_readme() -> Vec<Example> {
    vec![
        Example {
            heading: "Your first agent",
            before: "",
            after: "",
            replies: || vec![runs("opening-hours --day monday"), says("Until 6 pm.")],
            prints: &["Until 6 pm."],
            reads: &["9 am to 6 pm"],
        },
        Example {
            heading: "Hold a conversation",
            before: PY_SHOP,
            after: "",
            replies: || vec![says("28 x 1.75"), says("Studded ones.")],
            prints: &["Studded ones."],
            reads: &["And for winter?"],
        },
        Example {
            heading: "Get a typed answer",
            before: PY_SHOP,
            after: "",
            replies: || vec![says(r#"{"urgent": true, "summary": "The brakes fail."}"#)],
            prints: &["Call them: The brakes fail."],
            reads: &[],
        },
    ]
}

/// Run `examples`, which are those of the guide or the README at `path`.
fn typescript_works(path: &str, examples: &[Example]) {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/typescript");
    let sdk = sdk.canonicalize().expect("it is there");
    let packages = sdk.join("node_modules");
    if !packages.join("zod").exists() {
        let mut npm = Command::new("npm");
        npm.args(["ci", "--no-audit", "--no-fund"])
            .current_dir(&sdk);
        succeeds("npm ci", &npm.output().expect("npm runs"));
    }
    let place = tempfile::tempdir().expect("a folder");
    let place = place.path();
    std::fs::create_dir(place.join("node_modules")).expect("made");
    let ours = Path::new(env!("CARGO_MANIFEST_DIR")).join("agents/guide");
    for (name, folder) in [
        ("servo-agent-sdk", ours),
        ("zod", packages.join("zod")),
        ("@types", packages.join("@types")),
    ] {
        symlink(folder, place.join("node_modules").join(name)).expect("linked");
    }
    std::fs::write(place.join("package.json"), r#"{"type": "module"}"#).expect("written");
    // What a project that is strict has.
    let options = r#"{"compilerOptions": {"strict": true, "noEmit": true, "target": "es2023",
        "module": "nodenext", "types": ["node"], "allowImportingTsExtensions": true},
        "include": ["*.ts"]}"#;
    std::fs::write(place.join("tsconfig.json"), options).expect("written");

    let found = examples_of(Path::new(path), "ts");
    write_all(&found, examples, place, "ts");
    let mut tsc = Command::new(packages.join(".bin/tsc"));
    let checked = tsc.current_dir(place).output().expect("tsc runs");
    succeeds("the types of the examples", &checked);
    run_all(&found, examples, place, "ts", &|file| {
        let mut node = Command::new("node");
        node.arg(file);
        node
    });
}

fn python_works(path: &str, examples: &[Example]) {
    let found = examples_of(Path::new(path), "python");
    let place = tempfile::tempdir().expect("a folder");
    write_all(&found, examples, place.path(), "py");
    let runner = Path::new(env!("CARGO_MANIFEST_DIR")).join("agents/guide/run.py");
    run_all(&found, examples, place.path(), "py", &|file| {
        let mut python = Command::new("python3");
        python.arg(&runner).arg(file);
        python
    });
}

#[test]
fn every_example_for_typescript_works() {
    typescript_works(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/content/latest/reference/programmatic-agents-typescript.mdx"
        ),
        &in_typescript(),
    );
    typescript_works(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../sdk/typescript/README.md"
        ),
        &in_typescript_readme(),
    );
}

#[test]
fn every_example_for_python_works() {
    python_works(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/content/latest/reference/programmatic-agents-python.mdx"
        ),
        &in_python(),
    );
    python_works(
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../sdk/python/README.md"),
        &in_python_readme(),
    );
}
