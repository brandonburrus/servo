//! The question which model the critic asks.

use servo_agent_plugin_sdk::{
    ModelOffers, OfferedModel, OffersState, ProviderOffers, QuestionReply, QuestionRequest,
    Unusable,
};

/// The most models of one provider that are offered.
const MOST_OF_ONE: usize = 3;

/// What a choice stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Offer {
    /// This one, as `provider/model`.
    Model(String),
    /// Set up another provider first.
    Provider,
    Cancel,
}

#[derive(Debug)]
struct Row {
    offer: Offer,
    label: String,
    about: String,
    group: String,
    detail: String,
}

impl Row {
    fn new(offer: Offer, label: impl Into<String>) -> Self {
        Self {
            offer,
            label: label.into(),
            about: String::new(),
            group: String::new(),
            detail: String::new(),
        }
    }
}

/// The question, and what each of its choices stands for.
#[derive(Debug)]
pub(super) struct Question {
    text: String,
    rows: Vec<Row>,
    first: usize,
}

impl Question {
    /// Offer the models of every provider but that of `current`, which the session asks.
    /// The first model of `added`, which was just set up, is the one selected.
    pub(super) fn of(offers: &ModelOffers, current: &str, added: Option<&str>) -> Self {
        let (at, id) = current.split_once('/').unwrap_or((current, current));
        let here = offers.providers.iter().find(|it| it.name == at);
        let model = here.and_then(|it| it.models.iter().find(|model| model.id == id));
        let own = one_line(model.map_or(id, OfferedModel::called));
        let mut rows = Vec::new();
        let mut first = 0;
        for provider in &offers.providers {
            if provider.name == at || !answers(provider) {
                continue;
            }
            if added == Some(provider.name.as_str()) {
                first = rows.len();
            }
            rows.extend(models_of(provider, offers.default.as_deref()));
        }
        if rows.is_empty() {
            let company = one_line(here.map_or(at, ProviderOffers::called));
            return Self {
                text: format!(
                    "Only {company} is set up. A critic from another company finds other mistakes \
                     than {own}."
                ),
                rows: vec![
                    Row::new(Offer::Provider, "Set up another provider"),
                    Row::new(
                        Offer::Model(current.to_owned()),
                        format!("Use {own} as the critic"),
                    ),
                    Row::new(Offer::Cancel, "Cancel"),
                ],
                first: 0,
            };
        }
        rows.push(Row {
            about: "The model of this session".to_owned(),
            group: "Without another company".to_owned(),
            detail: "It starts without this conversation, but tends to miss the same things."
                .to_owned(),
            ..Row::new(Offer::Model(current.to_owned()), own)
        });
        rows.push(Row {
            detail: "Then you come back here with its models in the list.".to_owned(),
            ..Row::new(Offer::Provider, "+ Set up another provider")
        });
        tell_apart(&mut rows);
        Self {
            text: "Which model should look for mistakes?".to_owned(),
            rows,
            first,
        }
    }

    pub(super) fn request(&self) -> QuestionRequest {
        let of = |part: fn(&Row) -> &String| -> Vec<String> {
            let parts: Vec<String> = self.rows.iter().map(|row| part(row).clone()).collect();
            match parts.iter().all(String::is_empty) {
                true => Vec::new(),
                false => parts,
            }
        };
        let choices = self.rows.iter();
        let choices = choices.map(|row| (row.label.clone(), row.about.clone()));
        QuestionRequest::new(self.text.clone())
            .with_title("Critic")
            .with_explained(choices.collect(), self.first)
            .with_groups(of(|row| &row.group))
            .with_details(of(|row| &row.detail))
            .with_keys("Choose", "Cancel")
    }

    /// What the owner chose. `None` when they chose nothing.
    pub(super) fn chosen(&self, reply: &QuestionReply) -> Option<&Offer> {
        let QuestionReply::AnsweredChoices { choices, .. } = reply else {
            return None;
        };
        let label = choices.first()?;
        let row = self.rows.iter().find(|row| row.label == *label)?;
        Some(&row.offer)
    }
}

/// Whether the provider can be asked now, as far as that is known.
fn answers(provider: &ProviderOffers) -> bool {
    matches!(
        provider.state,
        OffersState::Listed | OffersState::FromCatalog | OffersState::FromConfig
    )
}

/// The models of `provider` to offer: the owner's default first, and then the newest.
fn models_of(provider: &ProviderOffers, default: Option<&str>) -> Vec<Row> {
    let name_of = |model: &OfferedModel| format!("{}/{}", provider.name, model.id);
    let is_default = |model: &OfferedModel| default == Some(name_of(model).as_str());
    let usable = provider.models.iter();
    // The critic starts empty, so that this conversation is too long for one is no matter.
    let usable = usable.filter(|model| model.unusable != Some(Unusable::NoTools));
    let mut offered: Vec<&OfferedModel> = usable.collect();
    if offered.iter().any(|model| model.featured) {
        offered.retain(|model| model.featured);
    }
    // A stable sort, so the rest stays newest first.
    offered.sort_by_key(|model| !is_default(model));
    offered.truncate(MOST_OF_ONE);
    let company = one_line(provider.called());
    let costs = |model: &OfferedModel| {
        let price = model.price?;
        Some((price.input_micros, price.output_micros))
    };
    let top = offered.first().and_then(|model| costs(model));
    let rows = offered.iter().enumerate();
    rows.map(|(at, model)| {
        let about = match (at, costs(model), top) {
            (0, ..) if is_default(model) => "Your default model",
            // Without a price the catalog doesn't know it, and then neither its date.
            (0, Some(_), _) => "Its newest model",
            (_, Some(this), Some(top)) if this.0 <= top.0 && this.1 < top.1 => "Costs less",
            _ => "",
        };
        Row {
            about: about.to_owned(),
            group: company.clone(),
            detail: format!(
                "{company} would get your request, the changes and the code around them."
            ),
            ..Row::new(Offer::Model(name_of(model)), one_line(model.called()))
        }
    })
    .collect()
}

/// Give rows with the same label the names that the config has for them.
fn tell_apart(rows: &mut [Row]) {
    let labels: Vec<String> = rows.iter().map(|row| row.label.clone()).collect();
    for row in rows {
        let same = labels.iter().filter(|label| **label == row.label).count();
        if let Offer::Model(model) = &row.offer
            && (same > 1 || row.label.is_empty())
        {
            row.label = one_line(model);
        }
    }
}

/// `text` as a choice can hold it: some providers put anything in the name of a model.
fn one_line(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ")
}
