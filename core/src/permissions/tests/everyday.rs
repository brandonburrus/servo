//! Lines a model writes every day. Calling one unreadable costs the owner a
//! question that no answer can settle for good.

use super::{check_commands, commands};

#[test]
fn everyday_lines_are_read() {
    let lines = [
        "ls -la",
        "cd core && cargo test -p servo-agent-core --lib -- --nocapture 2>&1 | tail -50",
        "cargo build --release 2>&1 | grep -E '^(warning|error)' | sort | uniq -c",
        "git log --oneline --graph --decorate -20",
        "git add -A && git commit -m \"feat(core): add a thing\" && git push -u origin HEAD",
        "git commit -m \"$(cat <<'EOF'\nfix(core): read a line (once)\n\nIt was read twice.\nEOF\n)\"",
        "git diff HEAD~1 -- '*.rs' | head -100",
        "git stash list | awk -F: '{print $1}'",
        "gh pr view 12 --json title,body --jq '.title + \": \" + .body'",
        "find . -name '*.rs' -not -path './target/*' | xargs wc -l | sort -n | tail -5",
        "find . -type f -name '*.orig' -exec rm -f {} +",
        "grep -rn \"TODO\" --include='*.rs' src/ | wc -l",
        "rg -n 'fn main' -g '!target' | head",
        "sed -n '10,20p' src/main.rs",
        "sed -i '' -e 's/foo/bar/g' -e \"s/a/b/\" src/*.rs",
        "awk '{ if ($1 > 0) { print $1, $2 } }' data.txt",
        "awk 'BEGIN { FS = \",\" } { sum += $2 } END { print sum }' x.csv",
        "curl -sS -X POST -H 'Content-Type: application/json' -d '{\"a\": {\"b\": 1}, \"c\": [1, 2]}' http://localhost:8080/x | jq .",
        "curl -d \"{\\\"a\\\": {\\\"b\\\": 1}, \\\"c\\\": 2}\" http://localhost",
        "jq '{a: .b, c: {d: 1, e: 2}}' x.json",
        "python3 -c 'import json, sys; print({k: v for k, v in {}.items()})'",
        "python3 - <<'EOF'\nimport os\nprint({\"a\": 1, \"b\": os.getcwd()})\nEOF",
        "node -e \"console.log(require('./package.json').version)\"",
        "cat > script.sh <<'EOF'\n#!/bin/bash\ncase \"$1\" in\n  a) echo a;;\n  *) echo b;;\nesac\nx=$((x + 1))\nEOF\nchmod +x script.sh && ./script.sh a",
        "cat <<EOF > config.json\n{\"home\": \"$HOME\", \"at\": \"$(date +%s)\"}\nEOF",
        "for f in src/*.rs; do echo \"== $f\"; head -5 \"$f\"; done",
        "for i in {1..5}; do curl -s localhost:80/$i && break || sleep 1; done",
        "for i in 1 2 3; do echo $((i * 2)); done",
        "for f in *.txt; do mv \"$f\" \"${f%.txt}.md\"; done",
        "while read -r line; do echo \"$line\"; done < input.txt",
        "while IFS= read -r line; do echo \"$line\"; done < <(git ls-files)",
        "i=0; while [ $i -lt 5 ]; do i=$((i+1)); sleep 1; done",
        "if [ ! -d \"$dir\" ]; then mkdir -p \"$dir\"; fi",
        "if [ -f package.json ] && [ ! -d node_modules ]; then npm ci; fi",
        "if [[ \"$OSTYPE\" == darwin* ]]; then brew list; else apt list; fi",
        "[[ $x =~ ^[0-9]+$ ]] && echo number",
        "if ! command -v rg >/dev/null 2>&1; then echo missing; fi",
        "test -f x && echo yes || echo no",
        "npm run build -- --mode production > build.log 2>&1; echo \"exit: $?\"",
        "npm test 2>&1 | tee test.log; exit ${PIPESTATUS[0]}",
        "set -euo pipefail; tmp=$(mktemp -d); trap 'rm -rf \"$tmp\"' EXIT; cp a \"$tmp/\"",
        "export PATH=\"$HOME/.cargo/bin:$PATH\"; cargo --version",
        "source venv/bin/activate && pip install -r requirements.txt",
        ". \"$HOME/.cargo/env\" && cargo build",
        "source $HOME/.nvm/nvm.sh",
        "NODE_ENV=test npx jest --watchAll=false src/x.test.ts",
        "RUST_LOG=debug cargo run -- --port 80 &",
        "server & pid=$!; sleep 2; kill $pid; wait $pid",
        "timeout 60 cargo test || echo 'timed out'",
        "sudo systemctl restart nginx",
        "docker run --rm -v \"$(pwd)\":/app -w /app node:20 npm test",
        "docker exec -it db psql -U me -c 'select * from t;'",
        "kubectl get pods -o jsonpath='{.items[*].metadata.name}'",
        "ssh host 'cd /srv && git pull'",
        "tar czf - src | ssh host 'tar xzf -'",
        "make -j\"$(nproc)\" all",
        "echo 'a b c' | tr ' ' '\\n' | sort -u",
        "echo \"${arr[@]}\"; arr=(a b c); arr+=(d); echo \"${#arr[@]} ${arr[0]}\"",
        "printf '%s\\n' \"${files[@]}\" | xargs -I{} cp {} backup/",
        "diff <(sort a.txt) <(sort b.txt)",
        "comm -12 <(ls a | sort) <(ls b | sort) > both",
        "ps aux | grep '[s]ervo' | awk '{print $2}' | xargs -r kill",
        "lsof -ti:3000 | xargs kill -9",
        "x=5; y=$((x * 2)); echo \"$y\"",
        "echo \"$(tput bold)done$(tput sgr0)\"",
        "version=$(grep '^version' Cargo.toml | head -1 | sed 's/.*\"\\(.*\\)\"/\\1/'); echo \"$version\"",
        "sqlite3 x.db \"select count(*) from t where a = 'b'\"",
        "perl -pi -e 's/a/b/' file",
        "ls *.{js,ts} 2>/dev/null",
        "mkdir -p src/{a,b}/c && touch src/{a,b}/c/mod.rs",
        "cp config.example.json config.json && chmod 600 config.json",
        "bash scripts/build.sh --release",
        "bash -c 'f() { echo {1,2}; }; f'",
        "env -i PATH=\"$PATH\" HOME=\"$HOME\" make",
        "date '+%Y-%m-%d %H:%M'",
        "# list them\nls\n# and count\nls | wc -l",
        "echo done;",
        "(cd plugins/tui && cargo test) && (cd core && cargo test)",
        "f() { local n=\"$1\"; echo \"hi $n\"; }; f you",
        "tail -n +2 x.csv | cut -d, -f1,3 | sort -t, -k2 -n",
        "open http://localhost:3000?x=1\\&y=2",
        "yes | head -3",
    ];
    let unread: Vec<String> = lines
        .iter()
        .filter_map(|line| commands(line).err().map(|why| format!("{line:?}\n  {why}")))
        .collect();
    assert!(unread.is_empty(), "{}", unread.join("\n"));
}

#[test]
fn a_brace_in_quotes_lists_nothing() {
    check_commands(&[
        ("a '{ x { y, z } }'", &["a { x { y, z } }"]),
        ("a \"{x,{y}}\" \\{b,c} '{'d,e}", &["a {x,{y}} {b,c} {d,e}"]),
        ("a {b,'}'} {\"c d\",e}", &["a b } c d e"]),
        ("a {$(b),'c,{'}", &["a ? c,{", "b"]),
    ]);
}

#[test]
fn the_home_folder_is_known_by_its_variable_too() {
    check_commands(&[
        (
            "a $HOME/x \"${HOME}/y\" ~/z",
            &["a /home/me/x /home/me/y /home/me/z"],
        ),
        ("$HOME/bin/a", &["/home/me/bin/a"]),
        ("a ${HOME:-x} ${HOME%/*}", &["a ? ?"]),
        ("HOME=/x; a $HOME ~", &["a ? ?"]),
    ]);
}
