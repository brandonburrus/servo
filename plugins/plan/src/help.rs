//! What `plan --help` prints.

pub(crate) const USAGE: &str = "usage: plan start WHY
       plan propose [WHY]
       plan done|open N...
       plan fail|drop|wait N WHY
       plan add [--under N|--before N] TASK
       plan show [--source]
       plan cancel WHY";

pub(crate) const HELP: &str = r#"usage: plan start WHY
       plan propose [WHY]
       plan done|open N...
       plan fail|drop|wait N WHY
       plan add [--under N|--before N] TASK
       plan show [--source]
       plan cancel WHY

Plans work with the user before you change anything, and keeps the tasks of an approved plan.

start    Turns plan mode on. Until the user answers your plan you can read, run commands, and
         write to the plan's folder, $SESSION/scratch, and folders that git ignores, and can't change
         the project. It prints the plan's folder, $SESSION/plan/<id>.
         Run it alone, not with other commands.
propose  Shows the user the plan: plan.md in the plan's folder. It is Markdown with a title and a
         list of tasks in its front matter. Each task is one line and is kept as you write it, so
         don't quote it:

             ---
             title: Keep sessions in SQLite
             tasks:
               - Add the store:
                   - any order:
                       - Write the schema
                       - Create sample sessions
                   - Add a migration
               - Read from SQLite
             ---

         Clear up what the user wants with `ask-user` before you write it, so that the plan has no
         open questions. What they left unanswered goes in as an assumption, marked as one.
         Say what you found, what you would do and why, and what you left out. Make each task
         something you can check, and put tasks below a task when it has parts. Tasks are done from
         top to bottom. Put those that don't need each other under `any order`. The user reads the
         plan with the other files in its folder, so put long details, samples, and pictures
         there. Nothing outside that folder goes with the plan. They may give it to a new session that knows nothing of this one, so
         write down what you decided and why, and which files matter.
         Draw diagrams as mermaid, not as pictures.
         It doesn't wait. End your turn: the answer comes as a message.
         To change a plan that was approved, edit plan.md, start its tasks from what `plan show
         --source` prints, and propose it again with WHY it changed. Do so when the approach changes, when
         the work grows well beyond the plan, or when a failed task breaks what comes after it.
         Smaller changes to the tasks are yours to make, with the commands below.
done     Marks tasks as done, by number. Put it behind the command that proves it:
         cargo test && plan done 1.2
         A number with tasks below it marks them all.
fail     Says that a task was tried and didn't work. WHY is shown to the user.
drop     Gives a task up that isn't needed or wanted any more. WHY is shown to the user.
wait     Says that a task can't go on. WHY says what it waits for.
open     Takes back done, fail, drop, or wait.
add      Adds a task that the plan missed: at the end, below task N, or before it.
show     Prints the tasks with their numbers and states, and where the plan's text is. --source
         prints them in the form of the front matter. A number stays with its task, also when the
         plan changes, so go by the order of the list and not by the numbers.
cancel   Leaves plan mode without a plan, for example when the work turned out to be small. WHY is
         shown to the user. When you started plan mode yourself and proposed nothing yet, it takes
         effect at once: go on without a plan. Otherwise it asks the user. End your turn then: the
         answer comes as a message.

Only the user can approve a plan.

Exit codes: 0 on success, 2 for bad usage, 1 when it is refused and for anything else."#;
