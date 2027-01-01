//! Commands whose work can be kept waiting.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::palette::Role;
use servo_agent_plugin_sdk::{
    Browser, BrowserCell, BrowserRow, BrowserSource, BrowserView, CommandActivity, Completion,
    FrontendServices, Page, PagePart, PageRow, Result, SessionHandle, Sheet, SlashCommand,
    SlashCommandEntry, SlashCommandOptions,
};

use super::desk::TYPED;
use super::host::{Call, Gates};

/// What a command says once its work is done.
pub(super) const DONE: &str = "the work is done";

/// The one row of a page, and the text behind it.
pub(super) const ROW: &str = "the only row";
pub(super) const DETAIL: &str = "all that is known of it";

/// What is said of the one way there is to finish a command's arguments.
pub(super) const OFFERED: &str = "the only one there is";

/// A command for each [`Manner`].
pub(super) fn commands(gates: &Arc<Gates>) -> Vec<Arc<SlashCommandEntry>> {
    [
        ("work", Manner::Plain),
        ("compute", Manner::Cancellable),
        ("block", Manner::Blocking),
        ("grind", Manner::Grinding),
        ("okf", Manner::Skill),
        ("rows", Manner::Page),
        ("look", Manner::Browser),
    ]
    .map(|(name, manner)| {
        let options = match manner {
            Manner::Skill => SlashCommandOptions::new().yielding().with_kind("Skill"),
            _ => SlashCommandOptions::new(),
        };
        let gates = Arc::clone(gates);
        let command = Works {
            name,
            gates,
            manner,
        };
        Arc::new(SlashCommandEntry::new(Arc::new(command), options))
    })
    .to_vec()
}

/// How the work of a command waits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Manner {
    Plain,
    Cancellable,
    /// It holds the thread it runs on.
    Blocking,
    /// The same, and it can be cancelled as far as anyone is told.
    Grinding,
    /// It loads a skill, which is a turn to send.
    Skill,
    /// It shows a page of one row, whose text is a [`Call::Detail`].
    Page,
    /// It shows a page to look through, whose one row is read by a [`Call::Detail`].
    Browser,
}

/// A command whose work is a [`Call::Command`].
struct Works {
    name: &'static str,
    gates: Arc<Gates>,
    manner: Manner,
}

#[async_trait]
impl SlashCommand for Works {
    fn name(&self) -> &str {
        self.name
    }

    fn summary(&self) -> &str {
        "works until the test lets it stop"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    fn cancellable(&self) -> bool {
        matches!(self.manner, Manner::Cancellable | Manner::Grinding)
    }

    async fn completions(
        &self,
        _args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Vec<Completion> {
        match self.gates.pass(Call::Completions).await {
            Ok(()) => vec![Completion::new(format!("it is {TYPED} as well"), OFFERED)],
            Err(_) => Vec::new(),
        }
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        match self.manner {
            Manner::Page => {
                let gates = Arc::clone(&self.gates);
                let row = PageRow::new([ROW]).with_detail_lazy(move || {
                    gates.block(Call::Detail);
                    DETAIL.to_owned()
                });
                return services.page(Page::table("Rows", ["Row"], vec![row])).await;
            }
            Manner::Browser => {
                let mark = BrowserCell::new("·", Role::Dim);
                let page = Browser::new(
                    vec![BrowserView::new("Everything", Vec::new())],
                    Vec::new(),
                    vec![BrowserRow::new(ROW, mark, vec![0])],
                );
                let sheets = Reads(Arc::clone(&self.gates));
                return services.page(Page::browser("Look", page, sheets)).await;
            }
            Manner::Blocking | Manner::Grinding => {
                // What it says wakes the loop, which must not then wait for this thread.
                services.print("one moment");
                self.gates.block(Call::Command);
            }
            _ => self.gates.pass(Call::Command).await?,
        }
        match self.manner {
            Manner::Skill => services.submit(format!("the {} skill", self.name)),
            _ => {
                services.print(DONE);
                Ok(())
            }
        }
    }
}

/// What answers for the row of [`Manner::Browser`].
struct Reads(Arc<Gates>);

impl BrowserSource for Reads {
    fn read(&self, _row: usize, _sheet: Sheet) -> Vec<PagePart> {
        self.0.block(Call::Detail);
        vec![PagePart::text(DETAIL)]
    }

    fn find(&self, _text: &str) -> Vec<usize> {
        self.0.block(Call::Detail);
        Vec::new()
    }
}

/// A command called `name` that does nothing but say `words`.
pub(super) fn says(name: &'static str, words: &'static str) -> Arc<SlashCommandEntry> {
    Arc::new(SlashCommandEntry::ordinary(Arc::new(Says { name, words })))
}

struct Says {
    name: &'static str,
    words: &'static str,
}

#[async_trait]
impl SlashCommand for Says {
    fn name(&self) -> &str {
        self.name
    }

    fn summary(&self) -> &str {
        "says one thing"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        services.print(self.words);
        Ok(())
    }
}
