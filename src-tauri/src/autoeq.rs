use regex::Regex;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AutoEqEntry {
    pub name: String,
    pub path: String,
}

/// Fetch the INDEX.md from AutoEq Github and parse it into a list of entries.
pub fn fetch_autoeq_index() -> Result<Vec<AutoEqEntry>, String> {
    let url = "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/INDEX.md";
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;

    let res = client.get(url).send().map_err(|e| e.to_string())?;
    let body = res.text().map_err(|e| e.to_string())?;

    let re = Regex::new(r"(?m)^- \[(.*?)\]\(\./(.*)\)$").unwrap();
    let mut entries = Vec::new();

    for cap in re.captures_iter(&body) {
        let name = cap[1].to_string();
        let path = cap[2].to_string();
        entries.push(AutoEqEntry { name, path });
    }

    Ok(entries)
}

/// Search for a headphone by name in the index. Returns the best match (or None).
pub fn search_headphone(query: &str) -> Result<Option<AutoEqEntry>, String> {
    let entries = fetch_autoeq_index()?;
    let query_lower = query.to_lowercase();

    // Find exact match first
    if let Some(entry) = entries
        .iter()
        .find(|e| e.name.to_lowercase() == query_lower)
    {
        return Ok(Some(entry.clone()));
    }

    // Find partial match
    if let Some(entry) = entries
        .iter()
        .find(|e| e.name.to_lowercase().contains(&query_lower))
    {
        return Ok(Some(entry.clone()));
    }

    Ok(None)
}

/// Fetch the 10-band FixedBandEQ parameters for a specific headphone.
/// Returns a vector of 10 gain values (in dB).
pub fn fetch_fixed_band_eq(entry: &AutoEqEntry) -> Result<Vec<f32>, String> {
    // The url needs to be encoded. The path in INDEX.md is already URL encoded.
    // The filename format is "{name} FixedBandEQ.txt". We need to url-encode the name.
    // Note: urlencoding::encode converts spaces to %20.
    let encoded_name = urlencoding::encode(&entry.name)
        .replace("+", "%20")
        .replace("%28", "(")
        .replace("%29", ")")
        .replace("%27", "'");
    let url = format!(
        "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/{}/{}%20FixedBandEQ.txt",
        entry.path, encoded_name
    );

    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;

    let res = client.get(&url).send().map_err(|e| e.to_string())?;

    if !res.status().is_success() {
        return Err(format!("Failed to fetch EQ data: HTTP {}", res.status()));
    }

    let body = res.text().map_err(|e| e.to_string())?;

    // Parse "Gain X dB"
    let re = Regex::new(r"Gain ([-\d.]+) dB").unwrap();
    let mut gains = Vec::new();

    for cap in re.captures_iter(&body) {
        if let Ok(gain) = cap[1].parse::<f32>() {
            gains.push(gain);
        }
    }

    if gains.len() >= 10 {
        // Just take the first 10
        Ok(gains.into_iter().take(10).collect())
    } else {
        Err(format!("Found {} bands, expected at least 10", gains.len()))
    }
}
