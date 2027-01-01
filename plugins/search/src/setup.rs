//! Asking the owner for a service, and for its key or address.

use servo_agent_plugin_sdk::{
    Asked, CommandIo, QuestionReply, QuestionRequest, Result, SecretValue,
};

use crate::http::Failure;
use crate::services::Service;
use crate::state::Ended;
use crate::text::cut;

/// About two rows of the box, so that the query cannot push the rest away.
const QUERY_SHOWN: usize = 110;

/// How a question ended.
#[derive(Debug)]
pub(crate) enum Said<T> {
    This(T),
    /// The owner went back, or said no in a box with none before it.
    Back,
    /// The call ended first.
    Cancelled,
    /// Nobody is there to answer.
    Nobody,
}

impl<T> Said<T> {
    fn of(asked: Asked, read: impl FnOnce(QuestionReply) -> Option<T>) -> Self {
        match asked {
            Asked::Answered(reply) => read(reply).map_or(Self::Back, Self::This),
            Asked::Declined => Self::Back,
            Asked::Cancelled => Self::Cancelled,
            _ => Self::Nobody,
        }
    }
}

/// One choice of the box with the services.
fn choice(service: Service) -> String {
    let about = match service {
        Service::Tavily => "1,000 free searches a month",
        Service::Firecrawl => "About 500 free searches a month",
        Service::Exa => "With your key: $10 of credit a month. May need a card",
        Service::Searxng | Service::Trial => "Your own server",
    };
    format!("{:<12}{about}", service.name())
}

const TRY: &str = "Use Exa's free trial";
const SET_UP: &str = "Set up a search service";
const WITHOUT: &str = "Continue without web search in this session";
const NOT_NOW: &str = "Not in this session";

/// What the owner wants in the first box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum First {
    Trial,
    SetUp,
}

/// How the owner wants to begin, for a search for `words` of the session or an `agent`.
pub(crate) async fn first(io: &mut CommandIo, words: &str, agent: bool) -> Result<Said<First>> {
    let who = if agent { "agent" } else { "model" };
    let question = format!(
        "Servo can search the web through a service of your choice: Exa, Tavily, Firecrawl, or \
         your own SearXNG server. To begin without an account, it uses Exa's free trial. The \
         trial allows only a few searches, and Exa may use them to train models.\n\nThe {who} \
         wants to search for: {}",
        cut(words, QUERY_SHOWN)
    );
    let choices = [TRY, SET_UP, NOT_NOW].map(str::to_owned);
    let question = QuestionRequest::new(question)
        .with_title("Web search")
        .with_choices(choices.into(), false)
        .with_only_choices()
        .with_keys("Choose", NOT_NOW);
    let asked = io.ask_question(&question).await?;
    Ok(Said::of(asked, |reply| match picked(&reply)? {
        TRY => Some(First::Trial),
        SET_UP => Some(First::SetUp),
        _ => None,
    }))
}

/// Tell the owner that the trial has ended because of `why`, and whether they set up a service.
/// `agent` says that the search is an agent's.
pub(crate) async fn paused(io: &mut CommandIo, why: Ended, agent: bool) -> Result<Said<()>> {
    let trial = match why {
        Ended::Limit => "and the limit of that trial has been reached",
        Ended::Network => "which does not work from this network",
    };
    let (who, holds) = match agent {
        true => (
            "agent",
            " Your answer holds for this session and all of its agents.",
        ),
        false => ("session", ""),
    };
    let question = format!(
        "Servo can search the web through a service of your choice: Exa, Tavily, Firecrawl, or \
         your own SearXNG server. Until you set one up, it uses Exa's free trial, {trial}.\n\n\
         This {who} has stopped. To go on, set up a search service, or continue without web \
         search.{holds}"
    );
    let question = QuestionRequest::new(question)
        .with_title("Web search is paused")
        .with_choices([SET_UP, WITHOUT].map(str::to_owned).into(), false)
        .with_only_choices()
        .with_keys("Choose", "Continue without search");
    let asked = io.ask_question(&question).await?;
    Ok(Said::of(asked, |reply| {
        (picked(&reply)? == SET_UP).then_some(())
    }))
}

fn picked(reply: &QuestionReply) -> Option<&str> {
    match reply {
        QuestionReply::AnsweredChoices { choices, .. } => choices.first().map(String::as_str),
        _ => None,
    }
}

/// Which service the owner sets up.
pub(crate) async fn service(io: &mut CommandIo) -> Result<Said<Service>> {
    let question = "Choose the service that gets your searches.";
    let question = QuestionRequest::new(question)
        .with_title("Set up web search")
        .with_choices(Service::ALL.map(choice).into(), false)
        .with_only_choices()
        .with_keys("Choose", "Back");
    let asked = io.ask_question(&question).await?;
    Ok(Said::of(asked, |reply| {
        let picked = picked(&reply)?;
        let mut all = Service::ALL.into_iter();
        all.find(|service| picked == choice(*service))
    }))
}

/// The key for `service`, after `refusal` when one did not do.
pub(crate) async fn key(
    io: &mut CommandIo,
    service: Service,
    refusal: Option<String>,
    kept: bool,
) -> Result<Said<SecretValue>> {
    let page = match service {
        Service::Tavily => "https://app.tavily.com",
        Service::Firecrawl => "https://www.firecrawl.dev/app/api-keys",
        Service::Exa | Service::Searxng | Service::Trial => "https://dashboard.exa.ai/api-keys",
    };
    let where_to = match kept {
        true => "It is kept in your keychain.",
        false => "It is kept until Servo closes.",
    };
    let question =
        format!("Make a key at {page} and paste it here.\n{where_to} The model never sees it.");
    let question = QuestionRequest::new(question)
        .with_title(title(service))
        .with_refusal(refusal)
        .with_secret()
        .with_keys("Check", "Back");
    let asked = io.ask_question(&question).await?;
    Ok(Said::of(asked, |reply| match reply {
        QuestionReply::Secret(key) => Some(SecretValue::new(key.expose_secret().trim())),
        _ => None,
    }))
}

/// The address of the owner's own server, as they typed it.
pub(crate) async fn address(io: &mut CommandIo, refusal: Option<String>) -> Result<Said<String>> {
    let question = "Enter the address of your SearXNG server, such as \
                    https://search.example.com.\nIts search.formats setting must include json.";
    let question = QuestionRequest::new(question)
        .with_title(title(Service::Searxng))
        .with_refusal(refusal)
        .with_one_line()
        .with_keys("Check", "Back");
    let asked = io.ask_question(&question).await?;
    Ok(Said::of(asked, |reply| match reply {
        QuestionReply::Answered(address) => Some(address),
        _ => None,
    }))
}

fn title(service: Service) -> String {
    format!("Set up web search: {}", service.name())
}

/// What went wrong with what the owner entered, in one line.
pub(crate) fn refusal(service: Service, failure: &Failure) -> String {
    let name = service.name();
    match failure {
        Failure::Limit => format!("{name} says that the limit of this key is reached."),
        Failure::Key => format!("{name} did not accept this key."),
        Failure::Network => format!("{name} does not work from this network."),
        Failure::NoJson => {
            "The server does not give JSON. Add json to search.formats in its settings.".to_owned()
        }
        Failure::NoAnswer(why) => format!("{name} was not usable: {why}."),
    }
}
