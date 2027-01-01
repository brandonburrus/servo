//! The commands that run without a question in `manual`, because they cannot
//! change anything.
//!
//! An entry names what it accepts and not what it refuses. Plain tools have
//! surprising options, such as `sort -o` and `rg --pre`, and a newer version can
//! add another.

use std::ffi::OsString;
use std::path::Path;

use servo_agent_plugin_sdk::resolve_links;

use super::find::{FindWord, read_find};
use super::git;
use super::line::{LineCommand, Text, Word};
use super::options::{Grammar, all, leading};
use super::tools::Tools;

/// How far a command gets on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Standing {
    ReadOnly,
    /// It is, as long as no program its configuration names would run.
    Git,
    Ordinary,
}

struct Entry {
    name: &'static str,
    /// The shell has it itself, so no file has to be found for it.
    builtin: bool,
    accepts: Accepts,
}

enum Accepts {
    /// These options, and any number of these operands.
    Options(Grammar, Operands),
    /// Any words at all: whatever they are, it only prints them or tests them.
    Words,
    /// The words of `find` that only look.
    Find,
    /// Any words after a format that is known.
    Format,
}

#[derive(Clone, Copy)]
enum Operands {
    Any,
    None,
    /// The second one would be written to.
    One,
    /// Each starts with `+`. Any other sets the clock.
    Formats,
}

/// An entry for a program with these letters and long names.
const fn tool(
    name: &'static str,
    flags: &'static str,
    valued: &'static str,
    long: &'static str,
) -> Entry {
    Entry {
        name,
        builtin: false,
        accepts: Accepts::Options(
            Grammar {
                flags,
                valued,
                long,
                ..Grammar::NONE
            },
            Operands::Any,
        ),
    }
}

/// The same, for one that also takes a number as an option.
const fn counted(
    name: &'static str,
    flags: &'static str,
    valued: &'static str,
    long: &'static str,
) -> Entry {
    Entry {
        name,
        builtin: false,
        accepts: Accepts::Options(
            Grammar {
                flags,
                valued,
                long,
                digits: true,
                ..Grammar::NONE
            },
            Operands::Any,
        ),
    }
}

const fn builtin(name: &'static str, accepts: Accepts) -> Entry {
    Entry {
        name,
        builtin: true,
        accepts,
    }
}

const fn letters(flags: &'static str) -> Grammar {
    Grammar {
        flags,
        ..Grammar::NONE
    }
}

const ENTRIES: [Entry; 36] = [
    builtin("cd", Accepts::Options(letters("LPe@"), Operands::Any)),
    builtin("pwd", Accepts::Options(letters("LP"), Operands::None)),
    tool(
        "ls",
        "1ABCFGHLNOPQRSUWXZabcdefghiklmnopqrstuvx",
        "",
        "all almost-all author block-size= classify? color? dereference directory file-type \
         format= full-time group-directories-first hide= human-readable ignore= inode kibibytes \
         literal no-group numeric-uid-gid quote-name quoting-style= recursive reverse \
         show-control-chars si size sort= time= time-style= zero",
    ),
    tool(
        "cat",
        "AETbenstuv",
        "",
        "number number-nonblank show-all show-ends show-nonprinting show-tabs squeeze-blank",
    ),
    counted(
        "head",
        "qvz",
        "cn",
        "bytes= lines= quiet silent verbose zero-terminated",
    ),
    counted(
        "tail",
        "Ffqrvz",
        "bcns",
        "bytes= follow? lines= pid= quiet retry silent sleep-interval= verbose zero-terminated",
    ),
    tool(
        "wc",
        "Lclmw",
        "",
        "bytes chars lines max-line-length total= words",
    ),
    tool(
        "stat",
        "FLlnqrsx",
        "cft",
        "cached= dereference file-system format= printf= terse",
    ),
    tool(
        "file",
        "0ILNbhiknr",
        "FPe",
        "brief dereference exclude= extension keep-going mime mime-encoding mime-type no-buffer \
         no-dereference no-pad print0 raw separator=",
    ),
    tool(
        "du",
        "0DHLPSabcghklmnsx",
        "BIdt",
        "all apparent-size block-size= bytes count-links dereference dereference-args exclude= \
         human-readable inodes max-depth= no-dereference null one-file-system separate-dirs si \
         summarize threshold= time? time-style= total",
    ),
    tool(
        "df",
        "HPYabghiklmn",
        "",
        "all block-size= direct exclude-type= human-readable inodes local output? portability \
         print-type si total type=",
    ),
    builtin("echo", Accepts::Words),
    builtin("printf", Accepts::Format),
    builtin("true", Accepts::Words),
    builtin("false", Accepts::Words),
    builtin("test", Accepts::Words),
    tool("basename", "az", "s", "multiple suffix= zero"),
    tool("dirname", "z", "", "zero"),
    tool(
        "realpath",
        "LPemqsz",
        "",
        "canonicalize canonicalize-existing canonicalize-missing logical no-symlinks physical \
         quiet relative-base= relative-to= strip zero",
    ),
    tool(
        "readlink",
        "efmnqsvz",
        "",
        "canonicalize canonicalize-existing canonicalize-missing no-newline quiet silent verbose \
         zero",
    ),
    tool("which", "as", "", "all"),
    builtin("type", Accepts::Options(letters("Pafpt"), Operands::Any)),
    Entry {
        name: "date",
        builtin: false,
        accepts: Accepts::Options(
            Grammar {
                flags: "Rju",
                valued: "drvz",
                attached: "I",
                long: "date= iso-8601? reference= rfc-3339= rfc-email universal utc",
                digits: false,
            },
            Operands::Formats,
        ),
    },
    tool(
        "uname",
        "amnoprsv",
        "",
        "all hardware-platform kernel-name kernel-release kernel-version machine nodename \
         operating-system processor",
    ),
    Entry {
        name: "whoami",
        builtin: false,
        accepts: Accepts::Options(Grammar::NONE, Operands::None),
    },
    counted(
        "grep",
        "EFGHILPRTUVZabchilnoqrsvwxyz",
        "ABCDdefm",
        "after-context= basic-regexp before-context= binary binary-files= byte-offset color? \
         colour? context= count dereference-recursive devices= directories= exclude= \
         exclude-dir= exclude-from= extended-regexp file= files-with-matches \
         files-without-match fixed-strings ignore-case include= include-dir= initial-tab \
         invert-match label= line-buffered line-number line-regexp max-count= no-filename \
         no-ignore-case no-messages null null-data only-matching perl-regexp quiet recursive \
         regexp= silent text with-filename word-regexp",
    ),
    tool(
        "rg",
        ".0FHILNPSUVabchilnopqsuvwx",
        "ABCEMTdefgjmrt",
        "after-context= before-context= binary block-buffered byte-offset case-sensitive color= \
         colors= column context= context-separator= count count-matches crlf encoding= engine= \
         field-context-separator= field-match-separator= file= files files-with-matches \
         files-without-match fixed-strings follow glob= glob-case-insensitive heading hidden \
         iglob= ignore-case ignore-file= include-zero invert-match json line-buffered \
         line-number line-regexp max-columns= max-columns-preview max-count= max-depth= \
         max-filesize= mmap multiline multiline-dotall no-config no-filename no-heading \
         no-ignore no-ignore-dot no-ignore-exclude no-ignore-files no-ignore-global \
         no-ignore-parent no-ignore-vcs no-line-number no-messages no-mmap no-unicode null \
         null-data one-file-system only-matching passthru path-separator= pcre2 pretty quiet \
         regexp= replace= smart-case sort= sortr= stats stop-on-nonmatch text threads= trim \
         type= type-add= type-list type-not= unrestricted vimgrep with-filename word-regexp",
    ),
    Entry {
        name: "find",
        builtin: false,
        accepts: Accepts::Find,
    },
    tool(
        "sort",
        "CMRVbcdfghimnrsuz",
        "kt",
        "check? debug dictionary-order field-separator= general-numeric-sort \
         human-numeric-sort ignore-case ignore-leading-blanks ignore-nonprinting key= merge \
         month-sort numeric-sort random-sort reverse stable unique version-sort zero-terminated",
    ),
    Entry {
        name: "uniq",
        builtin: false,
        accepts: Accepts::Options(
            Grammar {
                flags: "Dcdiuz",
                valued: "fsw",
                long: "all-repeated? check-chars= count group? ignore-case repeated skip-chars= \
                       skip-fields= unique zero-terminated",
                ..Grammar::NONE
            },
            Operands::One,
        ),
    },
    tool(
        "cut",
        "nswz",
        "bcdf",
        "bytes= characters= complement delimiter= fields= only-delimited output-delimiter= \
         zero-terminated",
    ),
    tool(
        "tr",
        "Ccdstu",
        "",
        "complement delete squeeze-repeats truncate-set1",
    ),
    counted(
        "diff",
        "BEHNPTZabcdeinpqrstuwy",
        "CDFILSUWXx",
        "brief color? context? exclude= expand-tabs ignore-all-space ignore-blank-lines \
         ignore-case ignore-file-name-case ignore-matching-lines= ignore-space-change \
         ignore-tab-expansion ignore-trailing-space label= left-column minimal new-file \
         no-dereference normal recursive report-identical-files show-c-function side-by-side \
         speed-large-files starting-file= strip-trailing-cr suppress-common-lines tabsize= text \
         unidirectional-new-file unified? width=",
    ),
    tool(
        "cmp",
        "blsxz",
        "in",
        "bytes= ignore-initial= print-bytes quiet silent verbose",
    ),
    tool(
        "comm",
        "123iz",
        "",
        "check-order nocheck-order output-delimiter= total zero-terminated",
    ),
    tool(
        "jq",
        "CMRSVacehjnrs",
        "",
        "arg== argjson== args ascii-output color-output compact-output exit-status indent= \
         join-output jsonargs monochrome-output null-input raw-input raw-output raw-output0 \
         rawfile== seq slurp slurpfile== sort-keys stream stream-errors tab unbuffered",
    ),
];

/// How a command stands with the list, whatever else is on the line.
pub(super) fn standing(command: &LineCommand, tools: &Tools<'_>) -> Standing {
    let arguments = &command.words[1..];
    let name = command.name();
    if !command.quiet {
        return Standing::Ordinary;
    }
    if name == "git" {
        // Git looks for its own helpers on `PATH`.
        let trusted = tools.real(name).is_some() && !tools.on_changed_path();
        return if trusted && git::only_reads(arguments) {
            Standing::Git
        } else {
            Standing::Ordinary
        };
    }
    let Some(entry) = ENTRIES.iter().find(|entry| entry.name == name) else {
        return Standing::Ordinary;
    };
    // What a wrapper runs is a file, even where the shell has the command itself.
    let real = tools.real(name).is_some() || entry.builtin && tools.on_path(name).is_none();
    let trusted =
        name != "rg" || trusts_ripgrep_config(std::env::var_os("RIPGREP_CONFIG_PATH"), tools);
    if real && trusted && accepts(&entry.accepts, arguments) {
        Standing::ReadOnly
    } else {
        Standing::Ordinary
    }
}

/// The words of a command on the list that it may take for files, the values of its
/// options among them. `None` when that cannot be told.
pub(super) fn named_paths(command: &LineCommand) -> Option<Vec<Word>> {
    let arguments = &command.words[1..];
    let entry = ENTRIES.iter().find(|entry| entry.name == command.name())?;
    match &entry.accepts {
        Accepts::Words if entry.name != "test" => Some(Vec::new()),
        Accepts::Format => Some(Vec::new()),
        Accepts::Words | Accepts::Find => Some(arguments.to_vec()),
        Accepts::Options(grammar, _) => {
            let given = all(arguments, grammar)?;
            // The file is the second of the two values these take.
            if given.has(&["rawfile", "slurpfile"]) {
                return None;
            }
            let values = given.options.into_iter().filter_map(|option| option.value);
            Some(given.operands.into_iter().cloned().chain(values).collect())
        }
    }
}

/// Whether the options ripgrep reads from a file, which can name a program to
/// run, are out of the line's reach.
pub(super) fn trusts_ripgrep_config(named: Option<OsString>, tools: &Tools<'_>) -> bool {
    named.is_none_or(|file| {
        let file = Path::new(&file);
        file.is_absolute() && !tools.can_be_written(&resolve_links(file))
    })
}

fn accepts(accepts: &Accepts, arguments: &[Word]) -> bool {
    match accepts {
        Accepts::Words => true,
        Accepts::Format => arguments.first().is_none_or(|format| {
            format
                .known()
                .is_some_and(|text| !text.starts_with('-') && !sets_a_variable(text))
        }),
        Accepts::Find => read_find(arguments)
            .is_ok_and(|words| words.iter().all(|word| matches!(word, FindWord::Looks))),
        Accepts::Options(grammar, Operands::One) => {
            // Options are read up to the first operand, as BSD tools read them.
            leading(arguments, grammar).is_some_and(|(_, at)| {
                let given = &arguments[at..];
                given.len() <= 1 && given.iter().all(Word::is_one)
            })
        }
        Accepts::Options(grammar, operands) => {
            let Some(read) = all(arguments, grammar) else {
                return false;
            };
            let given = &read.operands;
            match operands {
                Operands::Any => true,
                Operands::None => given.is_empty(),
                // Read above.
                Operands::One => false,
                Operands::Formats => given
                    .iter()
                    .all(|word| word.text != Text::Number && word.lead().starts_with('+')),
            }
        }
    }
}

/// Whether a format has a `%n`, for which `printf` sets the variable it is given.
fn sets_a_variable(format: &str) -> bool {
    let mut rest = format;
    while let Some(at) = rest.find('%') {
        rest = &rest[at + 1..];
        if let Some(literal) = rest.strip_prefix('%') {
            rest = literal;
            continue;
        }
        let kind = rest.trim_start_matches(|letter: char| {
            letter.is_ascii_digit() || " #+-.*'hjlLqtz".contains(letter)
        });
        if kind.starts_with('n') {
            return true;
        }
    }
    false
}

/// The commands on the list, by name.
pub(crate) fn names() -> Vec<String> {
    let tools = ENTRIES.iter().map(|entry| entry.name.to_owned());
    tools.chain(git::names()).collect()
}
