use super::*;

const WORKFLOW: &str = r#"---
name: improve
description: "Improve a file: until it is good"
inputs:
  file (file): The file to improve
  score (number, default 8): The score to reach
  how (one of fast, slow, optional): How
limits: { cost: 3, time: 20 minutes }
---

# Improve
- repeat: up to 3 times, until Evaluate it.score >= {{score}}

## Evaluate it
- read only
- outputs: score (number), findings (list)

Score {{file}} from 1 to 10. Evaluate it well.
- not a setting: 3

## Optimize
- for each: finding in Evaluate it.findings
- at once: 2

Fix {{finding}}, as in {{Evaluate it.findings}}

```
# No heading
```

# Show
- run: git diff --stat {{file}}
"#;

/// `line` of the workflow with the sign of its ink before each stretch.
fn line(text: &str, wanted: &str) -> String {
    let workflow = parse(text).expect("it can be read");
    assert_eq!(check(&workflow), []);
    let snippet = Reader.read(text).expect("it is a workflow");
    let at = text
        .lines()
        .position(|line| line == wanted)
        .expect("a line");
    let sign = |ink| match ink {
        Ink::Plain => "·",
        Ink::Mark => "~",
        Ink::Part => "#",
        Ink::Name => "@",
        Ink::Code(Code::Keyword) => "k",
        Ink::Code(Code::Variable) => "v",
        Ink::Code(Code::Type) => "t",
        Ink::Code(Code::Constant) => "n",
        _ => "?",
    };
    let spans = snippet.lines[at].iter();
    let spans = spans.filter(|span| !span.text.trim().is_empty());
    let spans = spans.map(|span| format!("{}{}", sign(span.ink), span.text.trim()));
    spans.collect::<Vec<_>>().join(" ")
}

#[test]
fn each_part_of_a_workflow_has_its_ink() {
    for (wanted, painted) in [
        ("---", "~---"),
        ("name: improve", "kname ~: @improve"),
        (
            "description: \"Improve a file: until it is good\"",
            "kdescription ~: ·\"Improve a file: until it is good\"",
        ),
        ("inputs:", "kinputs ~:"),
        (
            "  file (file): The file to improve",
            "vfile ~( tfile ~): ·The file to improve",
        ),
        (
            "  score (number, default 8): The score to reach",
            "vscore ~( tnumber ~, kdefault n8 ~): ·The score to reach",
        ),
        (
            "  how (one of fast, slow, optional): How",
            "vhow ~( tone tof tfast ~, tslow ~, koptional ~): ·How",
        ),
        (
            "limits: { cost: 3, time: 20 minutes }",
            "klimits ~: ~{ kcost ~: n3 ~, ktime ~: n20 ·minutes ~}",
        ),
        ("# Improve", "~# #Improve"),
        (
            "- repeat: up to 3 times, until Evaluate it.score >= {{score}}",
            "~- krepeat ~: kup kto n3 ktimes ~, kuntil #Evaluate it ~. vscore ~>= ~{{ vscore ~}}",
        ),
        ("- read only", "~- kread only"),
        (
            "- outputs: score (number), findings (list)",
            "~- koutputs ~: vscore ~( tnumber ~), vfindings ~( tlist ~)",
        ),
        (
            "Score {{file}} from 1 to 10. Evaluate it well.",
            "·Score ~{{ vfile ~}} ·from 1 to 10. Evaluate it well.",
        ),
        ("- not a setting: 3", "·- not a setting: 3"),
        (
            "- for each: finding in Evaluate it.findings",
            "~- kfor each ~: vfinding kin #Evaluate it ~. vfindings",
        ),
        (
            "Fix {{finding}}, as in {{Evaluate it.findings}}",
            "·Fix ~{{ vfinding ~}} ·, as in ~{{ #Evaluate it ~. vfindings ~}}",
        ),
        ("# No heading", "·# No heading"),
        (
            "- run: git diff --stat {{file}}",
            "~- krun ~: ·git diff --stat ~{{ vfile ~}}",
        ),
    ] {
        assert_eq!(line(WORKFLOW, wanted), painted, "{wanted}");
    }
}

#[test]
fn the_colors_change_no_letter() {
    let snippet = Reader.read(WORKFLOW).expect("it is a workflow");
    let lines = snippet.lines.iter().map(|line| {
        let texts = line.iter().map(|span| span.text.as_str());
        texts.collect::<String>()
    });
    assert_eq!(
        lines.collect::<Vec<_>>(),
        WORKFLOW.lines().collect::<Vec<_>>()
    );
    assert_eq!(
        (snippet.kind.as_str(), snippet.tone),
        ("workflow", Role::Workflow)
    );
}

#[test]
fn only_a_workflow_that_could_start_is_one() {
    for text in [
        "",
        "# Improve",
        "---\ntitle: A page\n---\n# Improve\n",
        "---\nname: a-skill\ndescription: What it is for\n---\nDo it.\n",
        &WORKFLOW.replace("up to 3 times", "3 time or so"),
        &WORKFLOW.replace("{{file}} from", "{{fill}} from"),
    ] {
        assert_eq!(Reader.read(text), None, "{text}");
    }
}
