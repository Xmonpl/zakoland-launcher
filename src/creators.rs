use serde::Deserialize;
use std::sync::mpsc::Sender;

#[derive(Deserialize)]
pub struct Creator {
    pub slug: String,
    pub name: String,
}

pub struct Prompt {
    pub uuid: String,
    pub choices: Vec<Creator>,
    pub reply: Sender<String>,
}

pub fn valid_slug(value: &str) -> bool {
    value.len() <= 40
        && value.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub fn fetch(site: &str) -> Vec<Creator> {
    crate::net::api_agent_with_connect(5, 5)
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
    fn unavailable_list_and_invalid_slugs() {
        assert!(fetch("invalid-url").is_empty());
        assert!(valid_slug("") && valid_slug("jan-rp2"));
        assert!(!valid_slug("Jan RP") && !valid_slug(&"a".repeat(41)));
    }
}
