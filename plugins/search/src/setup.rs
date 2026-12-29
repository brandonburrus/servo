//! Asking the owner for a service, and for its key or address.

use servo_agent_sdk::{Asked, CommandIo, QuestionReply, QuestionRequest, Result, SecretValue};

use crate::http::Failure;
use crate::services::Service;
use crate::text::cut;

/// About two rows of the box, so that the query cannot push the rest away.
const QUERY_SHOWN: usize = 110;

/// How a question ended.
#[derive(Debug)]
pub(crate) enum Said<T> {
    This(T),
    /// The owner went back, or out of the first box.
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

/// One choice of the first box.
fn choice(service: Service) -> String {
    let about = match service {
        Service::Tavily => "1,000 free searches a month",
        Service::Firecrawl => "About 500 free searches a month",
        Service::Exa => "With your key: $10 of credit a month. May need a card",
        Service::Searxng => "Your own server",
    };
    format!("{:<12}{about}", service.name())
}

/// Which service the owner wants, for a search for `words`.
pub(crate) async fn service(io: &mut CommandIo, words: &str) -> Result<Said<Service>> {
    let question = format!(
        "Servo can search the web through a service of your choice: Exa, Tavily, Firecrawl, or \
         your own SearXNG server.\n\nThe model wants to search for: {}",
        cut(words, QUERY_SHOWN)
    );
    let question = QuestionRequest::new(question)
        .with_title("Set up web search")
        .with_choices(Service::ALL.map(choice).into(), false)
        .with_only_choices()
        .with_keys("Choose", "Not in this session");
    let asked = io.ask_question(&question).await?;
    Ok(Said::of(asked, |reply| match reply {
        QuestionReply::AnsweredChoices { choices, .. } => {
            Service::ALL.into_iter().find(|service| {
                choices
                    .first()
                    .is_some_and(|said| *said == choice(*service))
            })
        }
        _ => None,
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
        Service::Exa | Service::Searxng => "https://dashboard.exa.ai/api-keys",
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
        Failure::NoJson => {
            "The server does not give JSON. Add json to search.formats in its settings.".to_owned()
        }
        Failure::NoAnswer(why) => format!("{name} was not usable: {why}."),
    }
}
