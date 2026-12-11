//! External items: a reading another program writes to a file, such as the
//! usage limits of an AI subscription. Pulsar only draws it; the writer
//! decides what it means.
//!
//! `%LOCALAPPDATA%\Pulsar\external\<slot>.json`, written whole (write a
//! temporary file, then rename it over the old one):
//!
//! ```json
//! {
//!   "title": "Claude",
//!   "value": 42,
//!   "table": {
//!     "columns": ["Used", "Left", "Resets in"],
//!     "rows": [
//!       { "label": "5 hours", "values": ["42%", "58%", "3:12"] },
//!       { "label": "Week", "values": ["61%", "39%", "2 d 11:02"] }
//!     ]
//!   },
//!   "rows": [
//!     { "label": "5 hours", "value": "42% · resets 18:30" },
//!     { "label": "Week", "value": "61% · resets Mon 09:00" }
//!   ],
//!   "updated_at": 1765440000,
//!   "open": "https://claude.ai/settings/usage"
//! }
//! ```
//!
//! `value` is a percentage, 0 to 100, drawn on the overlay. `title` heads the
//! popup; `table` comes first in it, a label and up to four aligned columns
//! a row under optional headings, then `rows`, a label and a value each.
//! `updated_at` (Unix seconds) adds how long ago the reading was taken.
//! Every field may be left out.
//!
//! Clicking the item leaves `<slot>.refresh` beside the file, for the writer
//! to take as a request for a fresh reading; Pulsar runs nothing itself.
//! Shift+click opens `open`, which must be an `https://` address.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;

use crate::metric::{ItemKind, MetricKey, Snapshot, Source, SourceError, SourceId};

/// Larger files are not read: a reading is a few hundred bytes.
const MAX_BYTES: u64 = 64 * 1024;
/// At most this many popup rows, each cut to `MAX_TEXT` characters.
const MAX_ROWS: usize = 12;
const MAX_TEXT: usize = 80;
/// Table columns besides the label.
const MAX_COLUMNS: usize = 4;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ExternalReading {
    pub title: Option<String>,
    pub value: Option<f64>,
    pub table: Option<ExternalTable>,
    pub rows: Vec<ExternalRow>,
    pub updated_at: Option<f64>,
    /// An `https://` address; anything else is dropped.
    pub open: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ExternalRow {
    pub label: String,
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ExternalTable {
    /// Headings over the value columns; empty for none.
    pub columns: Vec<String>,
    pub rows: Vec<ExternalTableRow>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ExternalTableRow {
    pub label: String,
    pub values: Vec<String>,
}

impl ExternalTable {
    fn clean(mut self) -> Option<Self> {
        self.columns.truncate(MAX_COLUMNS);
        self.columns = self.columns.iter().map(|c| plain(c)).collect();
        self.rows.truncate(MAX_ROWS);
        for row in &mut self.rows {
            row.label = plain(&row.label);
            row.values.truncate(MAX_COLUMNS);
            row.values = row.values.iter().map(|v| plain(v)).collect();
        }
        (!self.rows.is_empty()).then_some(self)
    }
}

impl ExternalReading {
    pub fn parse(text: &str) -> Option<Self> {
        let mut reading: Self = serde_json::from_str(text.trim_start_matches('\u{FEFF}')).ok()?;
        reading.value = reading
            .value
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 100.0));
        reading.title = reading.title.map(|t| plain(&t)).filter(|t| !t.is_empty());
        reading.table = reading.table.and_then(ExternalTable::clean);
        reading.rows.truncate(MAX_ROWS);
        for row in &mut reading.rows {
            row.label = plain(&row.label);
            row.value = plain(&row.value);
        }
        reading.updated_at = reading.updated_at.filter(|t| t.is_finite() && *t > 0.0);
        reading.open = reading.open.filter(|url| web_address(url));
        Some(reading)
    }

    /// Seconds since `updated_at`, never negative.
    pub fn age_seconds(&self, now: SystemTime) -> Option<f64> {
        let now = now.duration_since(UNIX_EPOCH).ok()?.as_secs_f64();
        self.updated_at.map(|at| (now - at).max(0.0))
    }
}

/// One line of at most `MAX_TEXT` characters, without control characters.
fn plain(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_TEXT)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Only a plain `https://` address may be opened from a file another
/// program writes: no other scheme, no spaces, no control characters.
fn web_address(url: &str) -> bool {
    url.len() <= 2048
        && url.len() > "https://".len()
        && url
            .get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// Asks the writer for a fresh reading: leaves `<slot>.refresh` beside the
/// file. Nothing happens if no writer looks for it.
pub fn request_external_refresh(slot: u8) {
    let Some(path) = external_path(slot) else {
        return;
    };
    let marker = path.with_extension("refresh");
    if let Err(e) = std::fs::write(&marker, b"") {
        log::warn!(
            "could not ask for a fresh reading in {}: {e}",
            marker.display()
        );
    }
}

/// The file an external item reads; `slot` counts from 1.
pub fn external_path(slot: u8) -> Option<PathBuf> {
    crate::paths::data_dir().map(|dir| dir.join("external").join(format!("{slot}.json")))
}

/// The reading in `slot`'s file, for the popup; `None` while there is none.
pub fn read_external(slot: u8) -> Option<ExternalReading> {
    let path = external_path(slot)?;
    if std::fs::metadata(&path).ok()?.len() > MAX_BYTES {
        return None;
    }
    ExternalReading::parse(&std::fs::read_to_string(path).ok()?)
}

/// The slot of an external item.
pub fn external_slot(kind: ItemKind) -> Option<u8> {
    match kind {
        ItemKind::External1 => Some(1),
        ItemKind::External2 => Some(2),
        _ => None,
    }
}

/// Reads the file again only when it changed.
pub struct ExternalSource {
    slot: u8,
    seen: Option<(SystemTime, u64)>,
    value: Option<f64>,
}

impl ExternalSource {
    pub fn new(slot: u8) -> Self {
        Self {
            slot,
            seen: None,
            value: None,
        }
    }
}

impl Source for ExternalSource {
    fn id(&self) -> SourceId {
        SourceId::External
    }

    fn sample(&mut self, out: &mut Snapshot) -> Result<(), SourceError> {
        let path = external_path(self.slot)
            .ok_or_else(|| SourceError::Unavailable("no data folder".into()))?;
        let Ok(meta) = std::fs::metadata(&path) else {
            self.seen = None;
            self.value = None;
            return Err(SourceError::Unavailable(format!(
                "waiting for {}",
                path.display()
            )));
        };
        let stamp = (meta.modified().unwrap_or(UNIX_EPOCH), meta.len());
        if self.seen != Some(stamp) {
            // A file being replaced may be missing or half-written for a
            // moment; keep the last value until it reads whole.
            if let Some(reading) = read_external(self.slot) {
                self.value = reading.value;
                self.seen = Some(stamp);
            }
        }
        if let Some(value) = self.value {
            out.set(MetricKey::ExternalPercent(self.slot), value);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn reads_a_full_reading() {
        let r = ExternalReading::parse(
            r#"{"title":"Claude","value":42.5,"rows":[{"label":"5 h","value":"42%"}],"updated_at":100}"#,
        )
        .unwrap();
        assert_eq!(r.title.as_deref(), Some("Claude"));
        assert_eq!(r.value, Some(42.5));
        assert_eq!(r.rows.len(), 1);
        assert_eq!(r.rows[0].label, "5 h");
        assert_eq!(
            r.age_seconds(UNIX_EPOCH + Duration::from_secs(160)),
            Some(60.0)
        );
    }

    #[test]
    fn reads_a_table_and_keeps_it_in_bounds() {
        let r = ExternalReading::parse(
            r#"{"table":{"columns":["Used","Left","Resets in","a","b"],
                "rows":[{"label":"5 h","values":["33%","67%","3:12","x","y","z"]}]}}"#,
        )
        .unwrap();
        let table = r.table.unwrap();
        assert_eq!(table.columns.len(), MAX_COLUMNS);
        assert_eq!(table.rows[0].label, "5 h");
        assert_eq!(table.rows[0].values.len(), MAX_COLUMNS);
        assert_eq!(table.rows[0].values[2], "3:12");
        assert_eq!(
            ExternalReading::parse(r#"{"table":{"columns":["a"],"rows":[]}}"#)
                .unwrap()
                .table,
            None
        );
    }

    #[test]
    fn every_field_may_be_missing() {
        assert_eq!(
            ExternalReading::parse("{}"),
            Some(ExternalReading::default())
        );
        assert_eq!(ExternalReading::parse("not json"), None);
    }

    #[test]
    fn keeps_values_and_text_in_bounds() {
        let long = "x".repeat(200);
        let text =
            format!(r#"{{"value":250,"title":"a\nb","rows":[{{"label":"{long}","value":"ok"}}]}}"#);
        let r = ExternalReading::parse(&text).unwrap();
        assert_eq!(r.value, Some(100.0));
        assert_eq!(r.title.as_deref(), Some("a b"));
        assert_eq!(r.rows[0].label.chars().count(), MAX_TEXT);
        assert_eq!(
            ExternalReading::parse(r#"{"value":-3}"#).unwrap().value,
            Some(0.0)
        );
    }

    #[test]
    fn skips_a_byte_order_mark() {
        assert_eq!(
            ExternalReading::parse("\u{FEFF}{\"value\":7}")
                .unwrap()
                .value,
            Some(7.0)
        );
    }

    #[test]
    fn only_web_addresses_may_be_opened() {
        let open = |url: &str| {
            ExternalReading::parse(&format!(r#"{{"open":{url:?}}}"#))
                .unwrap()
                .open
        };
        assert_eq!(
            open("https://claude.ai/settings/usage").as_deref(),
            Some("https://claude.ai/settings/usage")
        );
        assert_eq!(
            open("HTTPS://example.com").as_deref(),
            Some("HTTPS://example.com")
        );
        for bad in [
            "http://example.com",
            "file:///C:/Windows/System32/cmd.exe",
            "calc.exe",
            "https://",
            "https://a b",
            "https://a\nb",
        ] {
            assert_eq!(open(bad), None, "{bad}");
        }
    }

    #[test]
    fn slots_count_from_one() {
        assert_eq!(external_slot(ItemKind::External1), Some(1));
        assert_eq!(external_slot(ItemKind::External2), Some(2));
        assert_eq!(external_slot(ItemKind::Cpu), None);
    }
}
