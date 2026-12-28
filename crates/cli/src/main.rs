use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use doppel_matcher::{
    evaluate, invoice_hash_hex, normalize_vendor, Decision, Invoice, VendorRegistry, Verdict,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

mod serve;

#[derive(Parser)]
#[command(
    name = "doppel",
    version,
    about = "Catch disguised duplicate invoices before a Stellar payment leaves"
)]
struct Cli {
    #[arg(
        long,
        global = true,
        env = "DOPPEL_HISTORY",
        default_value = "data/history.json"
    )]
    history: PathBuf,
    #[arg(
        long,
        global = true,
        env = "DOPPEL_VENDORS",
        default_value = "data/vendors.json"
    )]
    vendors: PathBuf,
    #[arg(
        long,
        global = true,
        env = "DOPPEL_PENDING",
        default_value = "data/pending.json"
    )]
    pending: PathBuf,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    Check {
        invoice: PathBuf,
    },
    Pay {
        invoice: PathBuf,
        #[arg(long, env = "DOPPEL_CONTRACT_ID")]
        contract_id: String,
        #[arg(long, env = "STELLAR_NETWORK", default_value = "testnet")]
        network: String,
        #[arg(long, env = "DOPPEL_OPERATOR", default_value = "doppel-operator")]
        source_account: String,
    },
    Approve {
        hash: String,
        #[arg(long, env = "DOPPEL_CONTRACT_ID")]
        contract_id: String,
        #[arg(long, env = "STELLAR_NETWORK", default_value = "testnet")]
        network: String,
        #[arg(long, env = "DOPPEL_APPROVER", default_value = "doppel-approver")]
        source_account: String,
    },
    Reject {
        hash: String,
        #[arg(long, env = "DOPPEL_CONTRACT_ID")]
        contract_id: String,
        #[arg(long, env = "STELLAR_NETWORK", default_value = "testnet")]
        network: String,
        #[arg(long, env = "DOPPEL_APPROVER", default_value = "doppel-approver")]
        source_account: String,
    },
    Eval {
        #[arg(long, default_value = "testdata/cases.json")]
        cases: PathBuf,
    },
    Serve {
        #[arg(long, env = "DOPPEL_CONTRACT_ID")]
        contract_id: Option<String>,
        #[arg(long, env = "STELLAR_NETWORK", default_value = "testnet")]
        network: String,
        #[arg(long, env = "DOPPEL_OPERATOR", default_value = "doppel-operator")]
        operator: String,
        #[arg(long, env = "DOPPEL_APPROVER", default_value = "doppel-approver")]
        approver: String,
        #[arg(long, env = "DOPPEL_SERVE_PORT", default_value_t = 8787)]
        port: u16,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PendingEntry {
    invoice: Invoice,
    vendor_id: String,
}

type PendingMap = BTreeMap<String, PendingEntry>;

#[derive(Debug, Deserialize)]
struct EvalData {
    #[allow(dead_code)]
    description: Option<String>,
    vendors: VendorRegistry,
    history: Vec<Invoice>,
    #[serde(default)]
    pending: Vec<Invoice>,
    cases: Vec<EvalCase>,
}

#[derive(Debug, Deserialize)]
struct EvalCase {
    id: String,
    category: String,
    expected: Verdict,
    #[allow(dead_code)]
    note: Option<String>,
    invoice: Invoice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InvoiceStatus {
    Paid,
    Held,
    Rejected,
    Missing,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Commands::Check { invoice } => {
            let invoice = read_invoice(&invoice)?;
            let history = load_history(&cli.history)?;
            let vendors = load_vendors(&cli.vendors)?;
            let pending = load_pending(&cli.pending)?;
            let decision = evaluate_invoice(&invoice, &history, &pending, &vendors);
            print_decision(&decision);
        }
        Commands::Pay {
            invoice,
            contract_id,
            network,
            source_account,
        } => {
            pay(
                &invoice,
                &cli.history,
                &cli.vendors,
                &cli.pending,
                &contract_id,
                &network,
                &source_account,
            )?;
        }
        Commands::Approve {
            hash,
            contract_id,
            network,
            source_account,
        } => {
            approve(
                &hash,
                &cli.history,
                &cli.pending,
                &contract_id,
                &network,
                &source_account,
            )?;
        }
        Commands::Reject {
            hash,
            contract_id,
            network,
            source_account,
        } => {
            reject(&hash, &cli.pending, &contract_id, &network, &source_account)?;
        }
        Commands::Eval { cases } => {
            eval(&cases)?;
        }
        Commands::Serve {
            contract_id,
            network,
            operator,
            approver,
            port,
        } => {
            let config = serve::ServeConfig {
                history_path: cli.history,
                vendors_path: cli.vendors,
                pending_path: cli.pending,
                contract_id: contract_id.filter(|value| !value.trim().is_empty()),
                network,
                operator,
                approver,
                port,
            };
            serve::run(config)?;
        }
    }
    Ok(())
}

fn pay(
    invoice_path: &Path,
    history_path: &Path,
    vendors_path: &Path,
    pending_path: &Path,
    contract_id: &str,
    network: &str,
    source_account: &str,
) -> Result<()> {
    let invoice = read_invoice(invoice_path)?;
    let mut history = load_history(history_path)?;
    let vendors = load_vendors(vendors_path)?;
    let mut pending = load_pending(pending_path)?;
    let decision = evaluate_invoice(&invoice, &history, &pending, &vendors);
    print_decision(&decision);

    let vendor_id = canonical_vendor_id(&invoice, &vendors)?;

    let hold = decision.is_hold();
    let hash = invoice_hash_hex(&invoice);
    let amount = invoice.amount.to_string();
    let hold_arg = if hold { "true" } else { "false" };

    println!(
        "Submitting invoice hash {hash} for vendor {vendor_id} (amount {amount}, hold={hold_arg})"
    );
    let output = invoke_submit(
        contract_id,
        network,
        source_account,
        &hash,
        &vendor_id,
        &amount,
        hold,
    )?;
    print_stellar_output(&output);

    let status = fetch_status(contract_id, network, source_account, &hash)?;
    println!("On-chain status: {}", status_name(status));

    match status {
        InvoiceStatus::Paid => {
            history.push(invoice);
            save_history(history_path, &history)?;
            println!("Payment recorded in {}", history_path.display());
        }
        InvoiceStatus::Held => {
            pending.insert(hash.clone(), PendingEntry { invoice, vendor_id });
            save_pending(pending_path, &pending)?;
            println!("Stored pending invoice {hash}; an approver must approve or reject it.");
        }
        other => {
            bail!("unexpected status after submit: {}", status_name(other));
        }
    }

    Ok(())
}

fn approve(
    hash: &str,
    history_path: &Path,
    pending_path: &Path,
    contract_id: &str,
    network: &str,
    source_account: &str,
) -> Result<()> {
    let normalized_hash = hash.trim().to_lowercase();
    let mut pending = load_pending(pending_path)?;

    println!("Approving held invoice {normalized_hash}");
    let output = invoke_approve(contract_id, network, source_account, &normalized_hash)?;
    print_stellar_output(&output);

    if let Some(entry) = pending.remove(&normalized_hash) {
        let mut history = load_history(history_path)?;
        history.push(entry.invoice);
        save_history(history_path, &history)?;
        save_pending(pending_path, &pending)?;
        println!(
            "Approved invoice recorded in {} for vendor {}",
            history_path.display(),
            entry.vendor_id
        );
    } else {
        println!(
            "Approved on-chain, but no pending local record matched {normalized_hash}; history was not updated."
        );
    }

    Ok(())
}

fn reject(
    hash: &str,
    pending_path: &Path,
    contract_id: &str,
    network: &str,
    source_account: &str,
) -> Result<()> {
    let normalized_hash = hash.trim().to_lowercase();

    println!("Rejecting held invoice {normalized_hash}");
    let output = invoke_reject(contract_id, network, source_account, &normalized_hash)?;
    print_stellar_output(&output);

    let mut pending = load_pending(pending_path)?;
    if pending.remove(&normalized_hash).is_some() {
        save_pending(pending_path, &pending)?;
        println!("Removed rejected invoice from {}", pending_path.display());
    }

    Ok(())
}

fn canonical_vendor_id(invoice: &Invoice, vendors: &VendorRegistry) -> Result<String> {
    match vendors.resolve(invoice) {
        Some(found) => Ok(found.vendor_id),
        None => {
            let normalized = normalize_vendor(&invoice.vendor);
            if normalized.is_empty() {
                bail!("cannot derive a vendor id from empty vendor name");
            }
            Ok(normalized)
        }
    }
}

fn invoke_submit(
    contract_id: &str,
    network: &str,
    source_account: &str,
    hash: &str,
    vendor_id: &str,
    amount: &str,
    hold: bool,
) -> Result<StellarOutput> {
    let args = vec![
        "contract".to_string(),
        "invoke".to_string(),
        "--id".to_string(),
        contract_id.to_string(),
        "--source-account".to_string(),
        source_account.to_string(),
        "--network".to_string(),
        network.to_string(),
        "--".to_string(),
        "submit".to_string(),
        "--invoice_hash".to_string(),
        hash.to_string(),
        "--vendor_id".to_string(),
        vendor_id.to_string(),
        "--amount".to_string(),
        amount.to_string(),
        "--hold".to_string(),
        hold.to_string(),
    ];
    run_stellar(&args)
}

fn invoke_approve(
    contract_id: &str,
    network: &str,
    source_account: &str,
    hash: &str,
) -> Result<StellarOutput> {
    let args = vec![
        "contract".to_string(),
        "invoke".to_string(),
        "--id".to_string(),
        contract_id.to_string(),
        "--source-account".to_string(),
        source_account.to_string(),
        "--network".to_string(),
        network.to_string(),
        "--".to_string(),
        "approve".to_string(),
        "--invoice_hash".to_string(),
        hash.to_string(),
    ];
    run_stellar(&args)
}

fn invoke_reject(
    contract_id: &str,
    network: &str,
    source_account: &str,
    hash: &str,
) -> Result<StellarOutput> {
    let args = vec![
        "contract".to_string(),
        "invoke".to_string(),
        "--id".to_string(),
        contract_id.to_string(),
        "--source-account".to_string(),
        source_account.to_string(),
        "--network".to_string(),
        network.to_string(),
        "--".to_string(),
        "reject".to_string(),
        "--invoice_hash".to_string(),
        hash.to_string(),
    ];
    run_stellar(&args)
}

fn fetch_status(
    contract_id: &str,
    network: &str,
    source_account: &str,
    hash: &str,
) -> Result<InvoiceStatus> {
    let args = vec![
        "contract".to_string(),
        "invoke".to_string(),
        "--id".to_string(),
        contract_id.to_string(),
        "--source-account".to_string(),
        source_account.to_string(),
        "--network".to_string(),
        network.to_string(),
        "--".to_string(),
        "status".to_string(),
        "--invoice_hash".to_string(),
        hash.to_string(),
    ];
    let output = run_stellar(&args)?;
    let lowered = output.stdout.to_lowercase();
    let result = lowered
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .to_string();

    if result.contains("paid") {
        Ok(InvoiceStatus::Paid)
    } else if result.contains("held") {
        Ok(InvoiceStatus::Held)
    } else if result.contains("rejected") {
        Ok(InvoiceStatus::Rejected)
    } else if result.contains("missing") {
        Ok(InvoiceStatus::Missing)
    } else {
        bail!(
            "could not parse invoice status from stellar output: {}",
            output.stdout
        )
    }
}

fn status_name(status: InvoiceStatus) -> &'static str {
    match status {
        InvoiceStatus::Paid => "Paid",
        InvoiceStatus::Held => "Held",
        InvoiceStatus::Rejected => "Rejected",
        InvoiceStatus::Missing => "Missing",
    }
}

struct StellarOutput {
    stdout: String,
    tx_hash: Option<String>,
}

fn run_stellar(args: &[String]) -> Result<StellarOutput> {
    let binary = std::env::var("STELLAR_BIN").unwrap_or_else(|_| "stellar".to_string());
    let output = Command::new(&binary)
        .args(args)
        .output()
        .with_context(|| format!("failed to run {binary}; is the Stellar CLI installed?"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if !output.status.success() {
        bail!(
            "{binary} {} failed with status {}\nstdout: {}\nstderr: {}",
            args.join(" "),
            output.status,
            stdout.trim(),
            stderr.trim()
        );
    }
    Ok(StellarOutput {
        stdout,
        tx_hash: extract_tx_hash(&stderr),
    })
}

fn extract_tx_hash(stderr: &str) -> Option<String> {
    stderr.lines().find_map(|line| {
        let marker = "/tx/";
        let start = line.find(marker)? + marker.len();
        let hash: String = line[start..]
            .chars()
            .take_while(|ch| ch.is_ascii_hexdigit())
            .collect();
        (hash.len() == 64).then_some(hash)
    })
}

fn print_stellar_output(output: &StellarOutput) {
    let trimmed = output.stdout.trim();
    if !trimmed.is_empty() && trimmed != "null" {
        println!("{trimmed}");
    }
    if let Some(hash) = &output.tx_hash {
        println!("Transaction hash: {hash}");
    }
}

fn print_decision(decision: &Decision) {
    match decision.verdict {
        Verdict::Clear => println!("Clear"),
        Verdict::Hold => {
            println!("Hold");
            for reason in &decision.reasons {
                println!("- [{}] {}", reason.code, reason.message);
            }
        }
    }
}

fn eval(cases_path: &Path) -> Result<()> {
    let raw = fs::read_to_string(cases_path)
        .with_context(|| format!("failed to read {}", cases_path.display()))?;
    let data: EvalData = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse {}", cases_path.display()))?;

    let baseline_hashes: BTreeSet<String> = data
        .history
        .iter()
        .chain(data.pending.iter())
        .map(invoice_hash_hex)
        .collect();

    let mut doppel = Tally::default();
    let mut baseline = Tally::default();
    let mut category_stats: BTreeMap<String, Tally> = BTreeMap::new();

    for case in &data.cases {
        let decision = evaluate(&case.invoice, &data.history, &data.pending, &data.vendors);
        let doppel_predicted = decision.verdict;
        let baseline_predicted = if baseline_hashes.contains(&invoice_hash_hex(&case.invoice)) {
            Verdict::Hold
        } else {
            Verdict::Clear
        };

        doppel.record(case.expected, doppel_predicted);
        baseline.record(case.expected, baseline_predicted);
        category_stats
            .entry(case.category.clone())
            .or_default()
            .record(case.expected, doppel_predicted);

        if case.expected == Verdict::Clear && doppel_predicted == Verdict::Hold {
            println!(
                "FALSE ALARM {} [{}]: {}",
                case.id,
                case.category,
                decision
                    .reasons
                    .iter()
                    .map(|reason| format!("[{}] {}", reason.code, reason.message))
                    .collect::<Vec<_>>()
                    .join("; ")
            );
        }
        if case.expected == Verdict::Hold && doppel_predicted == Verdict::Clear {
            println!("MISS {} [{}]", case.id, case.category);
        }
        if case.expected == Verdict::Clear && baseline_predicted == Verdict::Hold {
            println!("BASELINE FALSE ALARM {} [{}]", case.id, case.category);
        }
    }

    println!();
    println!("Synthetic evaluation set: {}", cases_path.display());
    println!("Cases: {}", data.cases.len());
    println!();
    print_tally("Doppel (fuzzy matcher)", &doppel);
    print_tally("Exact-hash baseline", &baseline);
    println!();
    println!("Per category (Doppel):");
    println!(
        "{:<26} {:>5} {:>6} {:>6} {:>12} {:>8}",
        "category", "cases", "holds", "misses", "false_alarm", "clears"
    );
    for (category, tally) in &category_stats {
        println!(
            "{:<26} {:>5} {:>6} {:>6} {:>12} {:>8}",
            category,
            tally.total(),
            tally.expected_hold,
            tally.misses,
            tally.false_alarms,
            tally.expected_clear
        );
    }

    Ok(())
}

fn print_tally(label: &str, tally: &Tally) {
    println!("{label}:");
    println!(
        "  catches: {}/{} (misses: {})",
        tally.catches, tally.expected_hold, tally.misses
    );
    println!(
        "  true clears: {}/{} (false alarms: {})",
        tally.true_clears, tally.expected_clear, tally.false_alarms
    );
    println!("  accuracy: {}/{}", tally.correct(), tally.total());
}

#[derive(Debug, Default)]
struct Tally {
    expected_hold: usize,
    expected_clear: usize,
    catches: usize,
    misses: usize,
    true_clears: usize,
    false_alarms: usize,
}

impl Tally {
    fn record(&mut self, expected: Verdict, predicted: Verdict) {
        match (expected, predicted) {
            (Verdict::Hold, Verdict::Hold) => {
                self.expected_hold += 1;
                self.catches += 1;
            }
            (Verdict::Hold, Verdict::Clear) => {
                self.expected_hold += 1;
                self.misses += 1;
            }
            (Verdict::Clear, Verdict::Clear) => {
                self.expected_clear += 1;
                self.true_clears += 1;
            }
            (Verdict::Clear, Verdict::Hold) => {
                self.expected_clear += 1;
                self.false_alarms += 1;
            }
        }
    }

    fn total(&self) -> usize {
        self.expected_hold + self.expected_clear
    }

    fn correct(&self) -> usize {
        self.catches + self.true_clears
    }
}

fn evaluate_invoice(
    invoice: &Invoice,
    history: &[Invoice],
    pending: &PendingMap,
    vendors: &VendorRegistry,
) -> Decision {
    let pending_invoices: Vec<Invoice> = pending
        .values()
        .map(|entry| entry.invoice.clone())
        .collect();
    evaluate(invoice, history, &pending_invoices, vendors)
}

fn read_invoice(path: &Path) -> Result<Invoice> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read invoice {}", path.display()))?;
    serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse invoice {}", path.display()))
}

fn load_history(path: &Path) -> Result<Vec<Invoice>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read history {}", path.display()))?;
    serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse history {}", path.display()))
}

fn save_history(path: &Path, history: &[Invoice]) -> Result<()> {
    write_json(path, history)
}

fn load_vendors(path: &Path) -> Result<VendorRegistry> {
    if !path.exists() {
        bail!(
            "vendors file {} not found; run scripts/deploy.sh or pass --vendors <file>",
            path.display()
        );
    }
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read vendors {}", path.display()))?;
    serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse vendors {}", path.display()))
}

fn load_pending(path: &Path) -> Result<PendingMap> {
    if !path.exists() {
        return Ok(PendingMap::new());
    }
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read pending invoices {}", path.display()))?;
    serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse pending invoices {}", path.display()))
}

fn save_pending(path: &Path, pending: &PendingMap) -> Result<()> {
    write_json(path, pending)
}

fn write_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
    }
    let mut encoded = serde_json::to_string_pretty(value)?;
    encoded.push('\n');
    fs::write(path, encoded).with_context(|| format!("failed to write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> VendorRegistry {
        let mut vendors = BTreeMap::new();
        vendors.insert("acme analytics".to_string(), "GACME".to_string());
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
    fn evaluates_new_invoice_against_pending_held_invoices() {
        let held = acme_invoice();
        let candidate = Invoice {
            number: "inv_42".to_string(),
            issued_day: 20_030,
            items: vec!["different".to_string()],
            ..acme_invoice()
        };
        let mut pending = PendingMap::new();
        pending.insert(
            "held-hash".to_string(),
            PendingEntry {
                invoice: held,
                vendor_id: "acme analytics".to_string(),
            },
        );

        let decision = evaluate_invoice(&candidate, &[], &pending, &registry());
        assert_eq!(decision.verdict, Verdict::Hold);
        assert!(decision
            .reasons
            .iter()
            .any(|reason| reason.code == "duplicate_number"));
    }
}
