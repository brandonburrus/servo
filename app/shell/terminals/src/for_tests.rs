//! Terminals for the tests of the page, in place of those of the app. Each line of its input is a call, with tabs
//! between its parts, and each line that it writes is something that a terminal said. What was typed and shown is in hexadecimal.

use servo_agent_app_terminals::{Open, Said, Size, Terminal};
use std::{collections::HashMap, io::BufRead as _, path::PathBuf};

fn main() {
    let mut all = HashMap::new();
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let parts: Vec<&str> = line.split('\t').collect();
        let size = |at: usize| Size {
            columns: parts[at].parse().expect("a number"),
            rows: parts[at + 1].parse().expect("a number"),
        };
        let id = parts[1].to_owned();
        match parts[0] {
            "open" => {
                let open = Open {
                    size: size(2),
                    shell: parts[4].into(),
                    folder: PathBuf::from(parts[5]),
                    marks: PathBuf::from(parts[6]),
                };
                let name = id.clone();
                let opened = Terminal::open(&open, move |it| match it {
                    Said::Shows(it) => println!("{name}\tshows\t{}", hex(&it)),
                    Said::Runs(it) => println!("{name}\truns\t{}", it.unwrap_or_default()),
                    Said::Over => println!("{name}\tover"),
                });
                match opened {
                    Ok(it) => drop(all.insert(id, it)),
                    Err(error) => println!("{id}\tfailed\t{error}"),
                }
            }
            "close" => drop(all.remove(&id)),
            call => {
                let Some(it) = all.get(&id) else { continue };
                match call {
                    "write" => it.write(&bytes(parts[2])),
                    "resize" => it.resize(size(2)),
                    _ => it.taken(),
                }
            }
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|it| format!("{it:02x}")).collect()
}

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hexadecimal"))
        .collect()
}
