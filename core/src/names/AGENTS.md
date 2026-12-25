# AGENTS.md

What a person names in a message, read for the model: files with `@`, skills with `/`.
The contract is `spec/tech/sessions.md#names-in-a-message`.

## How it fits

- `../names.rs` checks the ranges a sender gives (`check`, and `held` for ranges out of a
  log), says where names are read (`Lookup`, one for each session), and puts together
  what the model gets (`read`). `files.rs` reads a file, `skills.rs` runs a skill's
  command, and `index.rs` completes the name of a file.
- `Session::read_names` calls it when a turn starts and when a steered message is taken.
  `Driven::accept` (`core/src/actor.rs`) is the trust boundary: it checks the ranges of
  every message before the session takes it.
- The blocks a file is written in belong to the SDK (`mention_block`, `split_mentions`),
  since surfaces and stored logs are read back with them. Their spelling cannot change.

## Gotchas

- **These checks are the only guard** on files of the host that `@` sends to the model:
  no sandbox is around them. Keep the order in `files.rs`: canonicalize, check the folder
  and the protected paths, open once through `pinned`, check again.
- **Nothing here looks for a name.** Text that was pasted and text from a program or a
  model name nothing, and only the sender knows. A hook must not do it either: it sees
  what models write.
- **Read only once the provider is prepared.** What is read is recorded, and redaction
  may learn the key only then. The `user_message` hooks run after, on all of the text.
- **Redaction moves the ranges** of a message that waits. `moved` finds the names again
  in the redacted text and drops one that is gone.
- **The first message of a session that moved is read elsewhere** (`FirstNames`): in the
  folder it was typed in, with that session's skills and protected paths. Whatever the
  session is sent first uses that up. A client of a host says of each message in which
  session it was typed (`Lookup::typed_in`), since others send to the new session too, and
  one of theirs can be first.
- **`complete` never waits for a scan.** It answers from what is there and says with
  `reading` that more may come. A changed folder or changed protected paths drop the index.
