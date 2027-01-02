use serde_json::json;

use super::*;

fn with(query: &str, variables: Value) -> Result<Asks, Unclear> {
    let Value::Object(variables) = variables else {
        panic!("an object");
    };
    read(query, &variables)
}

fn changes(query: &str, variables: Value) -> (String, Value) {
    match with(query, variables) {
        Ok(Asks::Change(change)) => (change.name, Value::Object(change.input)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_query_changes_nothing() {
    for query in [
        "{ viewer { login } }",
        "query { viewer { login } }",
        "query Q($a: [String!] = [\"mutation {\"], $i: In = {a: 1}) @x { a(b: {c: \"}\"}) { ...f } } fragment f on A { b }",
        "fragment f on A { mutation } query { ...f }",
        "# mutation { a }\nquery { mutation: viewer { login } }",
        "query A { a } query B { b }",
    ] {
        assert_eq!(with(query, json!({})), Ok(Asks::Nothing), "{query}");
    }
}

#[test]
fn a_mutation_is_read_with_what_it_is_given() {
    let input = json!({"repositoryId": "R_1", "title": "a"});
    let gh = "mutation PullRequestCreate($input: CreatePullRequestInput!) {\n\
              createPullRequest(input: $input) { pullRequest { id url } } }";
    assert_eq!(
        changes(gh, json!({"input": input})),
        ("createPullRequest".to_owned(), input)
    );

    let literal = "mutation($id: ID!) { it: addComment(input: {subjectId: $id, body: \"a \\\"b\\\" }\", \
                   more: [1, true, null, ONE, \"\"\"x \\\"\"\" y\"\"\"]}) { clientMutationId } } \
                   fragment f on A { b }";
    assert_eq!(
        changes(literal, json!({"id": "I_1"})),
        (
            "addComment".to_owned(),
            json!({"subjectId": "I_1", "body": "a \"b\" }",
                "more": ["1", true, null, "ONE", "x \\\"\"\" y"]})
        )
    );
    // An id cannot hide behind an escape.
    let escaped = "mutation { addComment(input: {subjectId: \"\\u0049_1\"}) { a } }";
    assert_eq!(changes(escaped, json!({})).1, json!({"subjectId": "I_1"}));
}

#[test]
fn what_cannot_be_read_for_sure_is_refused() {
    for query in [
        "",
        "subscription { a }",
        "schema { query: A }",
        "mutation { a(input: {}) { b } c(input: {}) { d } }",
        "mutation { ...f } fragment f on Mutation { a(input: {}) { b } }",
        "mutation { ... on Mutation { a(input: {}) { b } } }",
        "mutation A { a(input: {}) { b } } query B { c }",
        "mutation A { a(input: {}) { b } } mutation B { a(input: {}) { b } }",
        "mutation($i: A = {id: \"x\"}) { a(input: $i) { b } }",
        "mutation($i: A) @x { a(input: $i) { b } }",
        "mutation { a(input: {}) @skip(if: true) { b } }",
        "mutation { a(input: {}, other: 1) { b } }",
        "mutation { a(id: \"x\") { b } }",
        "mutation { a(input: {id: \"x\", id: \"y\"}) { b } }",
        "mutation { a(input: $none) { b } }",
        "mutation { a { b } }",
        "mutation { a(input: {)} { b }",
        "mutation { a(input: {id: \"x",
        "{ a \u{feff} }",
        "{ a",
        "{ a }}",
    ] {
        assert_eq!(with(query, json!({})), Err(Unclear), "{query}");
    }
    let deep = format!(
        "mutation {{ a(input: {{b: {}{}}}) {{ c }} }}",
        "[".repeat(99),
        "]".repeat(99)
    );
    assert_eq!(with(&deep, json!({})), Err(Unclear));
}
