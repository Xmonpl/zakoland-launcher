use serde::Deserialize;
use std::sync::mpsc::Sender;

#[derive(Deserialize)]
pub struct Creator {
    pub slug: String,
    pub name: String,
    pub avatar: Option<String>,
}

pub struct Prompt {
    pub uuid: String,
    pub choices: Vec<Creator>,
    pub reply: Sender<String>,
    pub search: String,
}

impl Prompt {
    pub fn found(&self) -> Vec<&Creator> {
        let wanted = self.search.trim().to_lowercase();
        self.choices.iter().filter(|c| c.name.to_lowercase().contains(&wanted)).collect()
    }
}

pub fn valid_slug(value: &str) -> bool {
    value.len() <= 40
        && value.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub fn fetch(site: &str) -> Vec<Creator> {
    crate::net::api_agent(15)
        .get(&format!("{site}/api/tworcy"))
        .call()
        .ok()
        .and_then(|r| r.into_json::<Vec<Creator>>().ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|c| !c.slug.is_empty() && valid_slug(&c.slug) && !c.name.trim().is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_ignores_case_and_spaces() {
        let choices = serde_json::from_str(r#"[{"slug":"obezumy","name":"Obezumy","avatar":null},{"slug":"0zga","name":"0zga"}]"#).unwrap();
        let mut prompt = Prompt { uuid: String::new(), choices, reply: std::sync::mpsc::channel().0, search: String::new() };
        assert_eq!(prompt.found().len(), 2);
        prompt.search = " OBEZ".into();
        assert_eq!(prompt.found()[0].slug, "obezumy");
        prompt.search = "nikt".into();
        assert!(prompt.found().is_empty());
    }

    #[test]
    fn unavailable_list_and_invalid_slugs() {
        assert!(fetch("invalid-url").is_empty());
        assert!(valid_slug("") && valid_slug("jan-rp2"));
        assert!(!valid_slug("Jan RP") && !valid_slug(&"a".repeat(41)));
    }
}
