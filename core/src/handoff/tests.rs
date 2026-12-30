use super::*;

#[test]
fn the_model_is_asked_for_whatever_is_left_when_nothing_was_said() {
    let asked = request("  ", &HandoffTo::NewSession);

    assert_eq!(
        asked,
        "The user is handing work to someone who knows nothing about this session. Write the \
         message for them, as the user would write it.\n\
         \n\
         It goes to: a new session\n\
         Next: whatever is still left to do here\n\
         \n\
         Say what the goal is, what is done, what was decided and why, and what failed and \
         should not be tried again. Name the files that matter by path. Leave out everything \
         the next step doesn't need. Say what is unfinished or untested. End with the task.\n\
         \n\
         Answer with the message only, in at most 1,000 words. No command can be run for it."
    );
}

#[test]
fn the_model_is_told_who_it_goes_to_and_what_is_next() {
    let agent = HandoffTo::Agent {
        name: "reviewer".to_owned(),
        about: "Reads a change\nand says what is wrong".to_owned(),
    };
    let workflow = HandoffTo::Workflow {
        name: "build-and-review".to_owned(),
        about: String::new(),
    };

    let to_agent = request("review the tests", &agent);
    let to_workflow = request("finish it", &workflow);

    assert!(
        to_agent.contains(
            "\nIt goes to: the agent reviewer: Reads a change and says what is wrong\n\
             Next: review the tests\n"
        ),
        "{to_agent}"
    );
    assert!(
        to_workflow.contains("\nIt goes to: the workflow build-and-review\nNext: finish it\n"),
        "{to_workflow}"
    );
}
