use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use strsim::jaro_winkler;

pub const JW_VENDOR_THRESHOLD: f64 = 0.90;
pub const ITEM_JACCARD_THRESHOLD: f64 = 0.60;
pub const DATE_WINDOW_DAYS: u32 = 14;
pub const SUBSCRIPTION_DATE_WINDOW_DAYS: u32 = 35;
pub const MONTHLY_DATE_WINDOW_DAYS: u32 = 45;
pub const DEFAULT_AMOUNT_TOLERANCE_BPS: u32 = 100;
pub const MAX_AMOUNT_TOLERANCE_BPS: u32 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchPolicy {
    pub date_window_days: u32,
    pub amount_tolerance_bps: u32,
}

impl Default for MatchPolicy {
    fn default() -> Self {
        Self {
            date_window_days: DATE_WINDOW_DAYS,
            amount_tolerance_bps: DEFAULT_AMOUNT_TOLERANCE_BPS,
        }
    }
}

const LEGAL_SUFFIXES: &[&str] = &["ltd", "limited", "inc", "llc", "plc", "co"];

mod amount_as_string {
    use super::*;

    pub fn serialize<S: Serializer>(value: &i128, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&value.to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i128, D::Error> {
        let value = String::deserialize(deserializer)?;
        value.parse::<i128>().map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invoice {
    pub vendor: String,
    pub number: String,
    #[serde(with = "amount_as_string")]
    pub amount: i128,
    pub issued_day: u32,
    pub items: Vec<String>,
    pub wallet: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct VendorRegistry {
    pub vendors: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorMatch {
    pub vendor_id: String,
    pub wallet: String,
}

impl VendorRegistry {
    pub fn new(vendors: BTreeMap<String, String>) -> Self {
        Self { vendors }
    }

    pub fn insert(&mut self, vendor_id: impl Into<String>, wallet: impl Into<String>) {
        self.vendors.insert(vendor_id.into(), wallet.into());
    }

    pub fn get(&self, vendor_id: &str) -> Option<&str> {
        self.vendors.get(vendor_id).map(String::as_str)
    }

    pub fn resolve(&self, invoice: &Invoice) -> Option<VendorMatch> {
        let normalized = normalize_vendor(&invoice.vendor);
        if normalized.is_empty() {
            return None;
        }

        for (vendor_id, wallet) in &self.vendors {
            if normalize_vendor(vendor_id) == normalized {
                return Some(VendorMatch {
                    vendor_id: vendor_id.clone(),
                    wallet: wallet.clone(),
                });
            }
        }

        let mut best: Option<(f64, &String, &String)> = None;
        for (vendor_id, wallet) in &self.vendors {
            let candidate = normalize_vendor(vendor_id);
            if candidate.is_empty() {
                continue;
            }
            let score = jaro_winkler(&normalized, &candidate);
            if score >= JW_VENDOR_THRESHOLD
                && best
                    .as_ref()
                    .is_none_or(|(best_score, _, _)| score > *best_score)
            {
                best = Some((score, vendor_id, wallet));
            }
        }

        best.map(|(_, vendor_id, wallet)| VendorMatch {
            vendor_id: vendor_id.clone(),
            wallet: wallet.clone(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verdict {
    Clear,
    Hold,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reason {
    pub code: String,
    pub message: String,
    pub related_invoice: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    pub verdict: Verdict,
    pub reasons: Vec<Reason>,
}

impl Decision {
    pub fn is_hold(&self) -> bool {
        self.verdict == Verdict::Hold
    }
}

pub fn normalize_vendor(value: &str) -> String {
    let mut tokens: Vec<String> = value
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    while tokens
        .last()
        .is_some_and(|last| LEGAL_SUFFIXES.contains(&last.as_str()))
    {
        tokens.pop();
    }
    tokens.join(" ")
}

pub fn normalize_number(value: &str) -> String {
    let chars: Vec<char> = value.to_uppercase().chars().collect();
    let mut normalized = String::new();
    let mut index = 0;
    while index < chars.len() {
        let character = chars[index];
        if character.is_ascii_digit() {
            let start = index;
            while index < chars.len() && chars[index].is_ascii_digit() {
                index += 1;
            }
            let run: String = chars[start..index].iter().collect();
            let trimmed = run.trim_start_matches('0');
            if trimmed.is_empty() {
                normalized.push('0');
            } else {
                normalized.push_str(trimmed);
            }
        } else {
            if character.is_alphanumeric() {
                normalized.push(character);
            }
            index += 1;
        }
    }
    normalized
}

pub fn normalize_item(value: &str) -> String {
    value
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn item_jaccard(left: &[String], right: &[String]) -> f64 {
    let left: BTreeSet<String> = left
        .iter()
        .map(|item| normalize_item(item))
        .filter(|item| !item.is_empty())
        .collect();
    let right: BTreeSet<String> = right
        .iter()
        .map(|item| normalize_item(item))
        .filter(|item| !item.is_empty())
        .collect();
    let union = left.union(&right).count();
    if union == 0 {
        return 0.0;
    }
    let intersection = left.intersection(&right).count();
    intersection as f64 / union as f64
}

pub fn item_token_jaccard(left: &[String], right: &[String]) -> f64 {
    let left: BTreeSet<String> = left
        .iter()
        .flat_map(|item| {
            normalize_item(item)
                .split_whitespace()
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>()
        })
        .collect();
    let right: BTreeSet<String> = right
        .iter()
        .flat_map(|item| {
            normalize_item(item)
                .split_whitespace()
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>()
        })
        .collect();
    let union = left.union(&right).count();
    if union == 0 {
        return 0.0;
    }
    let intersection = left.intersection(&right).count();
    intersection as f64 / union as f64
}

pub fn item_similarity(left: &[String], right: &[String]) -> f64 {
    item_jaccard(left, right).max(item_token_jaccard(left, right))
}

pub fn amount_within_tolerance(left: i128, right: i128, tolerance_bps: u32) -> bool {
    if left == right {
        return true;
    }
    let tolerance_bps = tolerance_bps.min(MAX_AMOUNT_TOLERANCE_BPS);
    if tolerance_bps == 0 {
        return false;
    }
    let difference = left.abs_diff(right);
    let base = left.unsigned_abs().max(right.unsigned_abs());
    difference.saturating_mul(10_000) <= base.saturating_mul(u128::from(tolerance_bps))
}

pub fn same_vendor(left: &Invoice, right: &Invoice, registry: &VendorRegistry) -> bool {
    let left_name = normalize_vendor(&left.vendor);
    let right_name = normalize_vendor(&right.vendor);
    if !left_name.is_empty()
        && !right_name.is_empty()
        && (left_name == right_name || jaro_winkler(&left_name, &right_name) >= JW_VENDOR_THRESHOLD)
    {
        return true;
    }

    match (registry.resolve(left), registry.resolve(right)) {
        (Some(left_match), Some(right_match)) => left_match.vendor_id == right_match.vendor_id,
        _ => false,
    }
}

fn write_hash_field(buffer: &mut Vec<u8>, name: &str, value: &str) {
    buffer.extend_from_slice(name.as_bytes());
    buffer.push(b':');
    buffer.extend_from_slice(value.len().to_string().as_bytes());
    buffer.push(b':');
    buffer.extend_from_slice(value.as_bytes());
    buffer.push(b'\n');
}

pub fn invoice_hash(invoice: &Invoice) -> [u8; 32] {
    let mut buffer = Vec::new();
    write_hash_field(&mut buffer, "vendor", &invoice.vendor);
    write_hash_field(&mut buffer, "number", &invoice.number);
    write_hash_field(&mut buffer, "amount", &invoice.amount.to_string());
    write_hash_field(&mut buffer, "issued_day", &invoice.issued_day.to_string());
    write_hash_field(&mut buffer, "wallet", &invoice.wallet);
    Sha256::digest(&buffer).into()
}

pub fn invoice_hash_hex(invoice: &Invoice) -> String {
    hex::encode(invoice_hash(invoice))
}

pub fn evaluate(
    invoice: &Invoice,
    history: &[Invoice],
    pending: &[Invoice],
    registry: &VendorRegistry,
) -> Decision {
    evaluate_with_policy(invoice, history, pending, registry, &MatchPolicy::default())
}

pub fn evaluate_with_policy(
    invoice: &Invoice,
    history: &[Invoice],
    pending: &[Invoice],
    registry: &VendorRegistry,
    policy: &MatchPolicy,
) -> Decision {
    let mut reasons = Vec::new();

    match registry.resolve(invoice) {
        None => reasons.push(Reason {
            code: "vendor_not_registered".to_string(),
            message: format!(
                "no registered vendor matches name \"{}\" (normalized: \"{}\")",
                invoice.vendor,
                normalize_vendor(&invoice.vendor)
            ),
            related_invoice: None,
        }),
        Some(registered) => {
            if invoice.wallet != registered.wallet {
                reasons.push(Reason {
                    code: "wallet_mismatch".to_string(),
                    message: format!(
                        "invoice wallet {} differs from registered wallet {} for vendor {}",
                        display_or_missing(&invoice.wallet),
                        registered.wallet,
                        registered.vendor_id
                    ),
                    related_invoice: None,
                });
            }
        }
    }

    let number = normalize_number(&invoice.number);

    for (index, earlier) in history.iter().chain(pending.iter()).enumerate() {
        if !same_vendor(invoice, earlier, registry) {
            continue;
        }

        if !number.is_empty() && number == normalize_number(&earlier.number) {
            reasons.push(Reason {
                code: "duplicate_number".to_string(),
                message: format!(
                    "same vendor and normalized invoice number {} as earlier invoice \"{}\" from \"{}\" issued day {}",
                    number, earlier.number, earlier.vendor, earlier.issued_day
                ),
                related_invoice: Some(index),
            });
            continue;
        }

        let similarity = item_similarity(&invoice.items, &earlier.items);
        let day_gap = invoice.issued_day.abs_diff(earlier.issued_day);
        let amount_matches =
            amount_within_tolerance(invoice.amount, earlier.amount, policy.amount_tolerance_bps);
        if amount_matches
            && similarity >= ITEM_JACCARD_THRESHOLD
            && day_gap <= policy.date_window_days
        {
            reasons.push(Reason {
                code: "similar_recent_invoice".to_string(),
                message: format!(
                    "same vendor, amount {} (earlier amount {}), item similarity {:.2}, issued {} day(s) from earlier invoice \"{}\" from \"{}\" issued day {}",
                    invoice.amount,
                    earlier.amount,
                    similarity,
                    day_gap,
                    earlier.number,
                    earlier.vendor,
                    earlier.issued_day
                ),
                related_invoice: Some(index),
            });
        }
    }

    Decision {
        verdict: if reasons.is_empty() {
            Verdict::Clear
        } else {
            Verdict::Hold
        },
        reasons,
    }
}

fn display_or_missing(value: &str) -> &str {
    if value.is_empty() {
        "<empty>"
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn registry() -> VendorRegistry {
        let mut vendors = BTreeMap::new();
        vendors.insert("acme analytics".to_string(), "GACME".to_string());
        vendors.insert("northwind supply".to_string(), "GNORTH".to_string());
        vendors.insert("landlord".to_string(), "GRENT".to_string());
        VendorRegistry::new(vendors)
    }

    fn acme_invoice() -> Invoice {
        Invoice {
            vendor: "Acme Analytics Ltd.".to_string(),
            number: "INV-0042".to_string(),
            amount: 1_250_000,
            issued_day: 20_000,
            items: vec![
                "Monthly dashboard subscription".to_string(),
                "Data export add-on".to_string(),
            ],
            wallet: "GACME".to_string(),
        }
    }

    #[test]
    fn normalizes_vendor_names() {
        assert_eq!(
            normalize_vendor("  Acme   Analytics, Ltd. "),
            "acme analytics"
        );
        assert_eq!(normalize_vendor("ACME ANALYTICS LIMITED"), "acme analytics");
        assert_eq!(normalize_vendor("Acme Analytics Inc"), "acme analytics");
        assert_eq!(
            normalize_vendor("Acme Analytics Co. Ltd."),
            "acme analytics"
        );
        assert_eq!(normalize_vendor("Acme & Co"), "acme");
        assert_eq!(normalize_vendor("LLC"), "");
    }

    #[test]
    fn normalizes_invoice_numbers_per_digit_run() {
        assert_eq!(normalize_number("INV-0042"), "INV42");
        assert_eq!(normalize_number("inv 42"), "INV42");
        assert_eq!(normalize_number("INV-000042-A"), "INV42A");
        assert_eq!(normalize_number("001-002"), "12");
        assert_eq!(normalize_number("A-000-B"), "A0B");
        assert_eq!(normalize_number("INV/2026/0012"), "INV202612");
    }

    #[test]
    fn normalizes_items_and_computes_jaccard() {
        assert_eq!(
            normalize_item("  Mesh   Chair (black) "),
            "mesh chair black"
        );
        let left = vec!["Office Chair".to_string(), "Standing Desk".to_string()];
        let right = vec!["office chair!".to_string(), "Monitor Arm".to_string()];
        let score = item_jaccard(&left, &right);
        assert!((score - 1.0 / 3.0).abs() < 1e-9);
        assert_eq!(item_jaccard(&[], &[]), 0.0);
    }

    #[test]
    fn resolves_vendors_by_exact_and_fuzzy_name_only() {
        let reg = registry();
        let mut invoice = acme_invoice();
        assert_eq!(reg.resolve(&invoice).unwrap().vendor_id, "acme analytics");

        invoice.vendor = "Acme Analytcs Limited".to_string();
        assert_eq!(reg.resolve(&invoice).unwrap().vendor_id, "acme analytics");

        invoice.vendor = "Unknown Vendor".to_string();
        invoice.wallet = "GNORTH".to_string();
        assert!(
            reg.resolve(&invoice).is_none(),
            "wallet must not identify a vendor when the name is unmatched"
        );

        let decision = evaluate(&invoice, &[], &[], &registry());
        assert_eq!(decision.verdict, Verdict::Hold);
        assert_eq!(decision.reasons.len(), 1);
        assert_eq!(decision.reasons[0].code, "vendor_not_registered");

        invoice.vendor = "Northwind Supply".to_string();
        invoice.wallet = "GACME".to_string();
        assert_eq!(reg.resolve(&invoice).unwrap().vendor_id, "northwind supply");
        let decision = evaluate(&invoice, &[], &[], &registry());
        assert_eq!(decision.verdict, Verdict::Hold);
        assert_eq!(decision.reasons.len(), 1);
        assert_eq!(decision.reasons[0].code, "wallet_mismatch");
    }

    #[test]
    fn same_vendor_does_not_use_wallet_to_identify_vendors() {
        let reg = registry();
        let left = Invoice {
            vendor: "Unknown Vendor One".to_string(),
            wallet: "GNORTH".to_string(),
            ..acme_invoice()
        };
        let right = Invoice {
            vendor: "Unrelated Vendor Two".to_string(),
            wallet: "GNORTH".to_string(),
            ..acme_invoice()
        };
        assert!(!same_vendor(&left, &right, &reg));
    }

    #[test]
    fn holds_unregistered_vendor() {
        let invoice = Invoice {
            vendor: "Brand New Supplier".to_string(),
            wallet: "GNEW".to_string(),
            ..acme_invoice()
        };
        let decision = evaluate(&invoice, &[], &[], &registry());
        assert_eq!(decision.verdict, Verdict::Hold);
        assert_eq!(decision.reasons[0].code, "vendor_not_registered");
    }

    #[test]
    fn holds_wallet_mismatch() {
        let invoice = Invoice {
            wallet: "GATTACKER".to_string(),
            number: "INV-0099".to_string(),
            amount: 999,
            issued_day: 20_100,
            items: vec!["unrelated".to_string()],
            ..acme_invoice()
        };
        let decision = evaluate(&invoice, &[], &[], &registry());
        assert_eq!(decision.verdict, Verdict::Hold);
        assert!(decision.reasons.iter().any(|r| r.code == "wallet_mismatch"));
    }

    #[test]
    fn holds_disguised_number() {
        let earlier = acme_invoice();
        let invoice = Invoice {
            number: "inv_42".to_string(),
            issued_day: 20_030,
            items: vec!["different".to_string()],
            ..earlier.clone()
        };
        let decision = evaluate(&invoice, &[], &[earlier], &registry());
        assert_eq!(decision.verdict, Verdict::Hold);
        assert!(decision
            .reasons
            .iter()
            .any(|r| r.code == "duplicate_number"));
    }

    #[test]
    fn holds_misspelled_vendor_with_same_number() {
        let earlier = acme_invoice();
        let invoice = Invoice {
            vendor: "Acme Analytcs".to_string(),
            wallet: "GACME".to_string(),
            issued_day: 20_030,
            ..earlier.clone()
        };
        let decision = evaluate(&invoice, &[], &[earlier], &registry());
        assert_eq!(decision.verdict, Verdict::Hold);
        assert!(decision
            .reasons
            .iter()
            .any(|r| r.code == "duplicate_number"));
    }

    #[test]
    fn holds_invoice_matching_pending_duplicate_number() {
        let held = acme_invoice();
        let invoice = Invoice {
            number: "inv_42".to_string(),
            issued_day: 20_030,
            items: vec!["different".to_string()],
            ..acme_invoice()
        };
        let decision = evaluate(&invoice, &[], &[held], &registry());
        assert_eq!(decision.verdict, Verdict::Hold);
        assert!(decision
            .reasons
            .iter()
            .any(|r| r.code == "duplicate_number"));
    }

    #[test]
    fn holds_invoice_matching_pending_similar_recent_invoice() {
        let held = acme_invoice();
        let invoice = Invoice {
            number: "INV-0043".to_string(),
            issued_day: 20_010,
            items: vec![
                "monthly dashboard subscription".to_string(),
                "data export add-on".to_string(),
            ],
            ..acme_invoice()
        };
        let decision = evaluate(&invoice, &[], &[held], &registry());
        assert_eq!(decision.verdict, Verdict::Hold);
        assert!(decision
            .reasons
            .iter()
            .any(|r| r.code == "similar_recent_invoice"));
    }

    #[test]
    fn holds_recent_same_amount_similar_items() {
        let earlier = acme_invoice();
        let invoice = Invoice {
            vendor: "ACME ANALYTICS, INC".to_string(),
            number: "INV-0043".to_string(),
            issued_day: 20_010,
            items: vec![
                "monthly dashboard subscription".to_string(),
                "data export add-on".to_string(),
            ],
            ..earlier.clone()
        };
        let decision = evaluate(&invoice, &[], &[earlier], &registry());
        assert_eq!(decision.verdict, Verdict::Hold);
        assert!(decision
            .reasons
            .iter()
            .any(|r| r.code == "similar_recent_invoice"));
    }

    #[test]
    fn clears_monthly_bill_outside_date_window() {
        let earlier = Invoice {
            vendor: "Landlord".to_string(),
            number: "RENT-2026-11".to_string(),
            amount: 4_000_000,
            issued_day: 19_970,
            items: vec!["Monthly apartment rent".to_string()],
            wallet: "GRENT".to_string(),
        };
        let invoice = Invoice {
            vendor: "Landlord".to_string(),
            number: "RENT-2026-12".to_string(),
            amount: 4_000_000,
            issued_day: 20_000,
            items: vec!["Monthly apartment rent".to_string()],
            wallet: "GRENT".to_string(),
        };
        let decision = evaluate(&invoice, &[], &[earlier], &registry());
        assert_eq!(decision.verdict, Verdict::Clear);
        assert!(decision.reasons.is_empty());
    }

    #[test]
    fn clears_genuine_invoice_from_different_vendor() {
        let earlier = Invoice {
            vendor: "Northwind Supply".to_string(),
            number: "NF-100".to_string(),
            amount: 1_250_000,
            issued_day: 20_000,
            items: vec!["Monthly dashboard subscription".to_string()],
            wallet: "GNORTH".to_string(),
        };
        let invoice = acme_invoice();
        let decision = evaluate(&invoice, &[], &[earlier], &registry());
        assert_eq!(decision.verdict, Verdict::Clear);
    }

    #[test]
    fn amount_is_deserialized_from_string() {
        let json = r#"{
            "vendor": "Acme Analytics Ltd.",
            "number": "INV-0042",
            "amount": "1250000",
            "issued_day": 20000,
            "items": ["Monthly dashboard subscription"],
            "wallet": "GACME"
        }"#;
        let invoice: Invoice = serde_json::from_str(json).unwrap();
        assert_eq!(invoice.amount, 1_250_000);
        let encoded = serde_json::to_string(&invoice).unwrap();
        assert!(encoded.contains("\"amount\":\"1250000\""));
    }

    #[test]
    fn hash_is_deterministic_and_field_sensitive() {
        let invoice = acme_invoice();
        let hash = invoice_hash_hex(&invoice);
        assert_eq!(hash.len(), 64);
        assert_eq!(hash, invoice_hash_hex(&invoice));

        let mut changed = invoice.clone();
        changed.number = "INV-0043".to_string();
        assert_ne!(hash, invoice_hash_hex(&changed));

        let mut changed = invoice.clone();
        changed.issued_day += 1;
        assert_ne!(hash, invoice_hash_hex(&changed));

        let mut changed = invoice.clone();
        changed.amount += 1;
        assert_ne!(hash, invoice_hash_hex(&changed));

        let mut changed = invoice.clone();
        changed.vendor.push('!');
        assert_ne!(hash, invoice_hash_hex(&changed));
    }

    #[test]
    fn hash_changes_when_wallet_changes() {
        let genuine = acme_invoice();
        let mut fake = genuine.clone();
        fake.wallet = "GATTACKER".to_string();
        assert_ne!(invoice_hash_hex(&genuine), invoice_hash_hex(&fake));
    }

    #[test]
    fn holds_amounts_within_tolerance_with_similar_items() {
        let earlier = acme_invoice();
        let within = Invoice {
            number: "INV-0043".to_string(),
            amount: 1_262_500,
            issued_day: 20_010,
            ..earlier.clone()
        };
        let decision = evaluate(&within, &[], std::slice::from_ref(&earlier), &registry());
        assert_eq!(decision.verdict, Verdict::Hold);
        assert!(decision
            .reasons
            .iter()
            .any(|reason| reason.code == "similar_recent_invoice"));

        let outside = Invoice {
            number: "INV-0044".to_string(),
            amount: 1_275_000,
            issued_day: 20_010,
            ..earlier
        };
        let decision = evaluate(&outside, &[], &[acme_invoice()], &registry());
        assert_eq!(decision.verdict, Verdict::Clear);
    }

    #[test]
    fn amount_tolerance_alone_does_not_hold() {
        let earlier = acme_invoice();
        let invoice = Invoice {
            number: "INV-0043".to_string(),
            amount: 1_250_001,
            issued_day: 20_010,
            items: vec!["Strategy workshop".to_string()],
            ..earlier.clone()
        };
        let decision = evaluate(&invoice, &[], &[earlier], &registry());
        assert_eq!(decision.verdict, Verdict::Clear);
    }

    #[test]
    fn detects_reworded_line_items() {
        let earlier = acme_invoice();
        let invoice = Invoice {
            number: "INV-0043".to_string(),
            issued_day: 20_010,
            items: vec![
                "Subscription dashboard monthly".to_string(),
                "Add-on data export".to_string(),
            ],
            ..earlier.clone()
        };
        assert!(item_jaccard(&invoice.items, &earlier.items) < ITEM_JACCARD_THRESHOLD);
        let decision = evaluate(&invoice, &[], &[earlier], &registry());
        assert_eq!(decision.verdict, Verdict::Hold);
        assert!(decision
            .reasons
            .iter()
            .any(|reason| reason.code == "similar_recent_invoice"));
    }

    #[test]
    fn configurable_date_window_supports_subscription_cadence() {
        let earlier = acme_invoice();
        let invoice = Invoice {
            number: "INV-0043".to_string(),
            issued_day: 20_015,
            ..earlier.clone()
        };
        let default_decision = evaluate(&invoice, &[], std::slice::from_ref(&earlier), &registry());
        assert_eq!(default_decision.verdict, Verdict::Clear);

        let subscription_policy = MatchPolicy {
            date_window_days: SUBSCRIPTION_DATE_WINDOW_DAYS,
            ..MatchPolicy::default()
        };
        let subscription_decision =
            evaluate_with_policy(&invoice, &[], &[earlier], &registry(), &subscription_policy);
        assert_eq!(subscription_decision.verdict, Verdict::Hold);
        assert!(subscription_decision
            .reasons
            .iter()
            .any(|reason| reason.code == "similar_recent_invoice"));
    }
}
