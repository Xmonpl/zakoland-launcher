//! Pack release notes shown in the "Co nowego" window.

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::net::api_agent;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ChangelogEntry {
    pub version: String,
    /// ISO 8601 from the API; empty when only the local manifest is known.
    pub date: String,
    pub changelog: String,
    pub active: bool,
}

impl ChangelogEntry {
    /// `2026-12-21T…` as `21.12.2026`; empty for anything else.
    pub fn day(&self) -> String {
        match self.date.get(..10).map(|d| d.split('-').collect::<Vec<_>>()).as_deref() {
            Some([y, m, d]) => format!("{d}.{m}.{y}"),
            _ => String::new(),
        }
    }
}

#[derive(Deserialize)]
struct ChangelogResponse {
    releases: Vec<ChangelogEntry>,
}

pub fn fetch_changelog(api_base: &str) -> Result<Vec<ChangelogEntry>> {
    let resp = api_agent(10)
        .get(&format!("{api_base}/api/v1/changelog"))
        .call()
        .map_err(crate::shield::explain)
        .context("Nie udało się pobrać listy zmian")?;
    Ok(resp.into_json::<ChangelogResponse>()?.releases)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_api_entry_and_formats_day() {
        let body = r#"{"releases":[{"version":"26-2.5-335","date":"2026-12-21T18:04:05+00:00","changelog":"Saloon","active":true}]}"#;
        let mut entry = serde_json::from_str::<ChangelogResponse>(body).unwrap().releases.remove(0);
        assert_eq!(entry.day(), "21.12.2026");
        entry.date.clear();
        assert_eq!(entry.day(), "");
    }
}
