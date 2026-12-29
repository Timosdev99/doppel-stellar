use super::{
    canonical_vendor_id, evaluate_invoice_with_policy, fetch_status, invoke_approve, invoke_reject,
    invoke_submit, load_history, load_pending, load_vendors, save_history, save_pending,
    status_name, write_json, InvoiceStatus, PendingEntry, PendingMap,
};
use anyhow::{anyhow, bail, Context, Result};
use doppel_matcher::{
    invoice_hash_hex, item_similarity, normalize_number, Decision, Invoice, MatchPolicy, Reason,
    VendorRegistry,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

const MAX_BODY_BYTES: usize = 5 * 1024 * 1024;
const PAGE_HTML: &str = include_str!("serve.html");

const DEFAULT_SAMPLE_ACME_WALLET: &str = "GBPTEU7HPDO4ZHOKDRXMNNFHZ55PPTVCQZYASCWP7CXFSWPJRH7VIWVK";
const DEFAULT_SAMPLE_NORTHWIND_WALLET: &str =
    "GALWVMJJPXW3MBEKPVBIUSX7DUS3O6B4TVV4ICKD72QLREJRZWRI3CGF";
const DEFAULT_MAX_AUTO_AMOUNT: i128 = 10_000_000;

struct SampleDataset {
    history: Invoice,
    clean: Invoice,
    disguised: Invoice,
    above_cap: Invoice,
}

struct SampleHoldResult {
    tx_hash: Option<String>,
    warning: Option<String>,
}

pub struct ServeConfig {
    pub history_path: PathBuf,
    pub vendors_path: PathBuf,
    pub pending_path: PathBuf,
    pub contract_id: Option<String>,
    pub network: String,
    pub operator: String,
    pub approver: String,
    pub port: u16,
    pub policy: MatchPolicy,
}

struct Server {
    config: ServeConfig,
    port: u16,
}

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header_name, _)| header_name == name)
            .map(|(_, value)| value.as_str())
    }
}

struct Response {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
}

impl Response {
    fn json(status: u16, value: Value) -> Self {
        Self {
            status,
            content_type: "application/json; charset=utf-8",
            body: serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec()),
        }
    }

    fn html(body: &str) -> Self {
        Self {
            status: 200,
            content_type: "text/html; charset=utf-8",
            body: body.as_bytes().to_vec(),
        }
    }

    fn empty(status: u16) -> Self {
        Self {
            status,
            content_type: "text/plain; charset=utf-8",
            body: Vec::new(),
        }
    }
}

#[derive(Debug)]
struct ApiError {
    status: u16,
    message: String,
}

impl ApiError {
    fn bad(message: impl Into<String>) -> Self {
        Self {
            status: 400,
            message: message.into(),
        }
    }

    fn internal(error: anyhow::Error) -> Self {
        Self {
            status: 500,
            message: format!("{error:#}"),
        }
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(error: anyhow::Error) -> Self {
        Self::internal(error)
    }
}

type ApiResult<T> = std::result::Result<T, ApiError>;

pub fn run(config: ServeConfig) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", config.port))
        .with_context(|| format!("failed to bind http://127.0.0.1:{}", config.port))?;
    let port = listener.local_addr()?.port();
    let server = Server { config, port };

    println!("Doppel web UI listening on http://127.0.0.1:{port}");
    println!("  Network:  {}", server.config.network);
    match &server.config.contract_id {
        Some(contract_id) => println!("  Contract: {contract_id}"),
        None => println!(
            "  Contract: not configured (check/CSV import work; pay/approve/reject need DOPPEL_CONTRACT_ID)"
        ),
    }
    println!("  Bound to 127.0.0.1 only. Approve/reject are labeled as testnet actions.");
    println!("  Local demo shortcut: one user holds both operator and approver roles.");
    println!(
        "  Signing happens in the server-side Stellar CLI; keys are never sent to the browser."
    );

    for stream in listener.incoming() {
        match stream {
            Ok(mut stream) => {
                if let Err(error) = server.handle_connection(&mut stream) {
                    eprintln!("request error: {error:#}");
                }
            }
            Err(error) => eprintln!("connection error: {error}"),
        }
    }
    Ok(())
}

impl Server {
    fn handle_connection(&self, stream: &mut TcpStream) -> Result<()> {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));

        let request = {
            let mut reader = BufReader::new(&mut *stream);
            match read_request(&mut reader) {
                Ok(Some(request)) => request,
                Ok(None) => return Ok(()),
                Err(error) => {
                    let response =
                        Response::json(400, json!({"error": format!("Bad request: {error:#}")}));
                    drop(reader);
                    return write_response(stream, &response);
                }
            }
        };

        let response = self.process(request);
        write_response(stream, &response)
    }

    fn process(&self, request: Request) -> Response {
        let host = request.header("host").unwrap_or("");
        if !host_allowed(host, self.port) {
            return Response::json(
                403,
                json!({"error": "Forbidden: Host must be 127.0.0.1 or localhost on this serve port."}),
            );
        }

        if request.method == "POST" {
            let origin = request.header("origin").unwrap_or("");
            if !origin_allowed(origin, self.port) {
                return Response::json(
                    403,
                    json!({"error": "Forbidden: Origin must match this local serve origin."}),
                );
            }
            let content_type = request.header("content-type").unwrap_or("");
            let media_type = content_type.split(';').next().unwrap_or("").trim();
            if !media_type.eq_ignore_ascii_case("application/json") {
                return Response::json(
                    415,
                    json!({"error": "Content-Type must be application/json."}),
                );
            }
        }

        let result = match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/") => Ok(Response::html(PAGE_HTML)),
            ("GET", "/api/state") => self.api_state(),
            ("POST", "/api/check") => self.api_check(&request.body),
            ("POST", "/api/sample-data") => self.api_sample_data(),
            ("POST", "/api/pay") => self.api_pay(&request.body),
            ("POST", "/api/approve") => self.api_approve(&request.body),
            ("POST", "/api/reject") => self.api_reject(&request.body),
            ("POST", "/api/import-csv") => self.api_import_csv(&request.body),
            ("GET", "/favicon.ico") => Ok(Response::empty(204)),
            (_, "/") => Err(ApiError {
                status: 405,
                message: "Method not allowed".to_string(),
            }),
            _ => Err(ApiError {
                status: 404,
                message: "Not found".to_string(),
            }),
        };

        match result {
            Ok(response) => response,
            Err(error) => Response::json(error.status, json!({"error": error.message})),
        }
    }

    fn require_contract(&self) -> ApiResult<&str> {
        self.config.contract_id.as_deref().ok_or_else(|| {
            ApiError::bad(
                "No contract configured. Run scripts/deploy.sh, source .env, then restart doppel serve.",
            )
        })
    }

    fn load_ui_vendors(&self) -> Result<VendorRegistry> {
        if self.config.vendors_path.exists() {
            load_vendors(&self.config.vendors_path)
        } else {
            Ok(default_sample_vendors())
        }
    }

    fn sample_vendors(&self) -> Result<VendorRegistry> {
        let mut vendors = self.load_ui_vendors()?;
        for (vendor_id, wallet) in default_sample_vendors().vendors {
            vendors.vendors.entry(vendor_id).or_insert(wallet);
        }
        Ok(vendors)
    }

    fn api_state(&self) -> ApiResult<Response> {
        let history = load_history(&self.config.history_path)?;
        let vendors = self.load_ui_vendors()?;
        let pending = load_pending(&self.config.pending_path)?;
        let sample_vendors = self.sample_vendors()?;
        let max_auto_amount = configured_max_auto_amount();
        let sample_dataset = build_sample_dataset(&sample_vendors, max_auto_amount);
        let sample_history_hash = invoice_hash_hex(&sample_dataset.history);
        let samples = build_sample_payload(&sample_dataset, &sample_vendors, &history, &pending);

        let pending_list: Vec<Value> = pending
            .iter()
            .map(|(hash, entry)| {
                let mut other_pending = pending.clone();
                other_pending.remove(hash);
                let decision = evaluate_invoice_with_policy(
                    &entry.invoice,
                    &history,
                    &other_pending,
                    &vendors,
                    self.config.policy,
                );
                let other_invoices = pending_invoice_list(&other_pending);
                let case_payload = build_check_payload(
                    &entry.invoice,
                    &decision,
                    &history,
                    &other_invoices,
                    &vendors,
                );
                json!({
                    "hash": hash,
                    "vendor_id": entry.vendor_id,
                    "invoice": entry.invoice,
                    "reasons": case_payload.get("reasons").cloned().unwrap_or_else(|| json!([])),
                    "comparisons": case_payload.get("comparisons").cloned().unwrap_or_else(|| json!([])),
                })
            })
            .collect();
        let vendor_list: Vec<Value> = vendors
            .vendors
            .iter()
            .map(|(vendor_id, wallet)| {
                json!({
                    "vendor_id": vendor_id,
                    "wallet": wallet,
                })
            })
            .collect();

        Ok(Response::json(
            200,
            json!({
                "network": self.config.network,
                "contract_id": self.config.contract_id,
                "contract_configured": self.config.contract_id.is_some(),
                "operator": self.config.operator,
                "approver": self.config.approver,
                "vendors": vendor_list,
                "history": history,
                "pending": pending_list,
                "history_count": history.len(),
                "pending_count": pending.len(),
                "samples": samples,
                "sample_history_seeded": history.iter().any(|invoice| invoice_hash_hex(invoice) == sample_history_hash),
                "max_auto_amount": max_auto_amount.to_string(),
            }),
        ))
    }

    fn api_check(&self, body: &[u8]) -> ApiResult<Response> {
        let invoice = parse_invoice_body(body)?;
        let history = load_history(&self.config.history_path)?;
        let vendors = self.load_ui_vendors()?;
        let pending = load_pending(&self.config.pending_path)?;
        let pending_invoices = pending_invoice_list(&pending);
        let decision = evaluate_invoice_with_policy(
            &invoice,
            &history,
            &pending,
            &vendors,
            self.config.policy,
        );
        let payload =
            build_check_payload(&invoice, &decision, &history, &pending_invoices, &vendors);
        Ok(Response::json(200, payload))
    }

    fn api_pay(&self, body: &[u8]) -> ApiResult<Response> {
        let invoice = parse_invoice_body(body)?;
        let mut history = load_history(&self.config.history_path)?;
        let vendors = self.load_ui_vendors()?;
        let mut pending = load_pending(&self.config.pending_path)?;
        let decision = evaluate_invoice_with_policy(
            &invoice,
            &history,
            &pending,
            &vendors,
            self.config.policy,
        );
        let pending_invoices = pending_invoice_list(&pending);
        let mut payload =
            build_check_payload(&invoice, &decision, &history, &pending_invoices, &vendors);

        let contract_id = self.require_contract()?;
        let vendor_id = canonical_vendor_id(&invoice, &vendors)?;
        let hash = invoice_hash_hex(&invoice);
        let amount = invoice.amount.to_string();
        let hold = decision.is_hold();

        let output = invoke_submit(
            contract_id,
            &self.config.network,
            &self.config.operator,
            &hash,
            &vendor_id,
            &amount,
            hold,
        )
        .map_err(ApiError::internal)?;
        let status = fetch_status(
            contract_id,
            &self.config.network,
            &self.config.operator,
            &hash,
        )?;

        let recorded = match status {
            InvoiceStatus::Paid => {
                history.push(invoice.clone());
                save_history(&self.config.history_path, &history)?;
                "history"
            }
            InvoiceStatus::Held => {
                pending.insert(
                    hash.clone(),
                    PendingEntry {
                        invoice: invoice.clone(),
                        vendor_id: vendor_id.clone(),
                    },
                );
                save_pending(&self.config.pending_path, &pending)?;
                "pending"
            }
            other => {
                return Err(ApiError::bad(format!(
                    "Unexpected status after submit: {}",
                    status_name(other)
                )));
            }
        };

        if let Some(object) = payload.as_object_mut() {
            object.insert("action".to_string(), json!("pay"));
            object.insert("hash".to_string(), json!(hash));
            object.insert("vendor_id".to_string(), json!(vendor_id));
            object.insert("status".to_string(), json!(status_name(status)));
            object.insert("tx_hash".to_string(), json!(output.tx_hash));
            object.insert("recorded".to_string(), json!(recorded));
        }
        Ok(Response::json(200, payload))
    }

    fn api_sample_data(&self) -> ApiResult<Response> {
        let max_auto_amount = configured_max_auto_amount();
        let vendors = self.sample_vendors()?;
        let dataset = build_sample_dataset(&vendors, max_auto_amount);
        let mut history = load_history(&self.config.history_path)?;
        let mut pending = load_pending(&self.config.pending_path)?;

        let history_hash = invoice_hash_hex(&dataset.history);
        let history_added = if history
            .iter()
            .any(|invoice| invoice_hash_hex(invoice) == history_hash)
        {
            false
        } else {
            history.push(dataset.history.clone());
            true
        };

        write_json(&self.config.vendors_path, &vendors)?;
        if history_added {
            save_history(&self.config.history_path, &history)?;
        }

        let mut warnings = Vec::new();
        let mut holds = Vec::new();
        if let Some(contract_id) = self.config.contract_id.as_deref() {
            for (key, invoice, hold_flag) in [
                ("disguised", &dataset.disguised, true),
                ("above_cap", &dataset.above_cap, false),
            ] {
                match self.prepare_sample_hold(
                    contract_id,
                    &vendors,
                    &mut history,
                    &mut pending,
                    invoice,
                    hold_flag,
                ) {
                    Ok(result) => {
                        if let Some(tx_hash) = result.tx_hash {
                            holds.push(json!({"key": key, "tx_hash": tx_hash}));
                        }
                        if let Some(warning) = result.warning {
                            warnings.push(warning);
                        }
                    }
                    Err(error) => warnings.push(format!(
                        "Could not prepare the {key} sample hold: {error:#}"
                    )),
                }
            }
        } else {
            warnings.push(
                "No contract configured. Sample data works for local checks, but Approve/Reject need DOPPEL_CONTRACT_ID: run ./scripts/deploy.sh, source .env, and restart doppel serve.".to_string(),
            );
        }

        save_history(&self.config.history_path, &history)?;
        save_pending(&self.config.pending_path, &pending)?;

        let samples = build_sample_payload(&dataset, &vendors, &history, &pending);
        Ok(Response::json(
            200,
            json!({
                "ok": true,
                "history_added": history_added,
                "pending_total": pending.len(),
                "warnings": warnings,
                "holds": holds,
                "samples": samples,
            }),
        ))
    }

    fn prepare_sample_hold(
        &self,
        contract_id: &str,
        vendors: &VendorRegistry,
        history: &mut Vec<Invoice>,
        pending: &mut PendingMap,
        invoice: &Invoice,
        hold_flag: bool,
    ) -> Result<SampleHoldResult> {
        let hash = invoice_hash_hex(invoice);
        if pending.contains_key(&hash) {
            return Ok(SampleHoldResult {
                tx_hash: None,
                warning: None,
            });
        }
        let vendor_id = vendors
            .resolve(invoice)
            .map(|found| found.vendor_id)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "the sample vendor could not be resolved in the local registry; run ./scripts/deploy.sh or load sample data again"
                )
            })?;

        let current_status = fetch_status(
            contract_id,
            &self.config.network,
            &self.config.operator,
            &hash,
        )?;
        let mut tx_hash = None;

        let final_status = match current_status {
            InvoiceStatus::Held => InvoiceStatus::Held,
            InvoiceStatus::Paid => {
                if !history
                    .iter()
                    .any(|existing| invoice_hash_hex(existing) == hash)
                {
                    history.push(invoice.clone());
                }
                return Ok(SampleHoldResult {
                    tx_hash: None,
                    warning: Some(format!(
                        "Sample invoice {} is already Paid on this contract; no new hold was created.",
                        invoice.number
                    )),
                });
            }
            InvoiceStatus::Rejected => {
                return Ok(SampleHoldResult {
                    tx_hash: None,
                    warning: Some(format!(
                        "Sample invoice {} is already Rejected on this contract. Run ./scripts/demo.sh to deploy a fresh contract for new approve/reject actions.",
                        invoice.number
                    )),
                });
            }
            InvoiceStatus::Missing => {
                let output = invoke_submit(
                    contract_id,
                    &self.config.network,
                    &self.config.operator,
                    &hash,
                    &vendor_id,
                    &invoice.amount.to_string(),
                    hold_flag,
                )?;
                tx_hash = output.tx_hash;
                fetch_status(
                    contract_id,
                    &self.config.network,
                    &self.config.operator,
                    &hash,
                )?
            }
        };

        match final_status {
            InvoiceStatus::Held => {
                pending.insert(
                    hash,
                    PendingEntry {
                        invoice: invoice.clone(),
                        vendor_id,
                    },
                );
                Ok(SampleHoldResult {
                    tx_hash,
                    warning: None,
                })
            }
            InvoiceStatus::Paid => {
                if !history
                    .iter()
                    .any(|existing| invoice_hash_hex(existing) == hash)
                {
                    history.push(invoice.clone());
                }
                Ok(SampleHoldResult {
                    tx_hash,
                    warning: Some(format!(
                        "Sample invoice {} was Paid instead of held because the contract auto-pay cap is above the sample amount. Use DOPPEL_MAX_AUTO_AMOUNT=10000000 and rerun ./scripts/deploy.sh to see an above-cap hold.",
                        invoice.number
                    )),
                })
            }
            InvoiceStatus::Rejected => Ok(SampleHoldResult {
                tx_hash,
                warning: Some(format!(
                    "Sample invoice {} ended in Rejected status on the contract.",
                    invoice.number
                )),
            }),
            InvoiceStatus::Missing => Err(anyhow::anyhow!(
                "the sample invoice remained Missing after submission; check data/deploy.log or run ./scripts/check-prerequisites.sh and retry"
            )),
        }
    }

    fn api_approve(&self, body: &[u8]) -> ApiResult<Response> {
        let hash = parse_hash_body(body)?;
        let contract_id = self.require_contract()?;
        let mut pending = load_pending(&self.config.pending_path)?;
        let entry = pending
            .get(&hash)
            .cloned()
            .ok_or_else(|| ApiError::bad(format!("No pending held invoice matches hash {hash}")))?;

        let output = invoke_approve(
            contract_id,
            &self.config.network,
            &self.config.approver,
            &hash,
        )
        .map_err(ApiError::internal)?;

        let mut history = load_history(&self.config.history_path)?;
        pending.remove(&hash);
        history.push(entry.invoice.clone());
        save_history(&self.config.history_path, &history)?;
        save_pending(&self.config.pending_path, &pending)?;

        Ok(Response::json(
            200,
            json!({
                "ok": true,
                "action": "approve",
                "network": self.config.network,
                "status": "Paid",
                "hash": hash,
                "vendor_id": entry.vendor_id,
                "invoice": entry.invoice,
                "tx_hash": output.tx_hash,
                "message": format!("Approved on {} and moved to paid history.", self.config.network),
            }),
        ))
    }

    fn api_reject(&self, body: &[u8]) -> ApiResult<Response> {
        let hash = parse_hash_body(body)?;
        let contract_id = self.require_contract()?;
        let mut pending = load_pending(&self.config.pending_path)?;
        let entry = pending
            .get(&hash)
            .cloned()
            .ok_or_else(|| ApiError::bad(format!("No pending held invoice matches hash {hash}")))?;

        let output = invoke_reject(
            contract_id,
            &self.config.network,
            &self.config.approver,
            &hash,
        )
        .map_err(ApiError::internal)?;

        pending.remove(&hash);
        save_pending(&self.config.pending_path, &pending)?;

        Ok(Response::json(
            200,
            json!({
                "ok": true,
                "action": "reject",
                "network": self.config.network,
                "status": "Rejected",
                "hash": hash,
                "vendor_id": entry.vendor_id,
                "invoice": entry.invoice,
                "tx_hash": output.tx_hash,
                "message": format!("Rejected on {}.", self.config.network),
            }),
        ))
    }

    fn api_import_csv(&self, body: &[u8]) -> ApiResult<Response> {
        #[derive(Deserialize)]
        struct CsvImportBody {
            csv: String,
        }

        let body: CsvImportBody = serde_json::from_slice(body)
            .map_err(|error| ApiError::bad(format!("Invalid CSV import body: {error}")))?;
        let incoming =
            parse_history_csv(&body.csv).map_err(|error| ApiError::bad(format!("{error:#}")))?;

        let mut history = load_history(&self.config.history_path)?;
        let mut seen: BTreeSet<String> = history.iter().map(invoice_hash_hex).collect();
        let mut imported = 0usize;
        let mut skipped_duplicates = 0usize;
        for invoice in incoming {
            if seen.insert(invoice_hash_hex(&invoice)) {
                history.push(invoice);
                imported += 1;
            } else {
                skipped_duplicates += 1;
            }
        }
        if imported > 0 {
            save_history(&self.config.history_path, &history)?;
        }

        Ok(Response::json(
            200,
            json!({
                "ok": true,
                "imported": imported,
                "skipped_duplicates": skipped_duplicates,
                "history_count": history.len(),
            }),
        ))
    }
}

fn configured_max_auto_amount() -> i128 {
    std::env::var("DOPPEL_MAX_AUTO_AMOUNT")
        .ok()
        .and_then(|value| value.trim().parse::<i128>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_MAX_AUTO_AMOUNT)
}

fn default_sample_vendors() -> VendorRegistry {
    let mut vendors = BTreeMap::new();
    vendors.insert(
        "acme analytics".to_string(),
        env_wallet("DOPPEL_ACME_WALLET", DEFAULT_SAMPLE_ACME_WALLET),
    );
    vendors.insert(
        "northwind supply".to_string(),
        env_wallet("DOPPEL_NORTHWIND_WALLET", DEFAULT_SAMPLE_NORTHWIND_WALLET),
    );
    VendorRegistry::new(vendors)
}

fn env_wallet(name: &str, fallback: &str) -> String {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

fn sample_wallet(
    vendors: &VendorRegistry,
    vendor_id: &str,
    env_name: &str,
    fallback: &str,
) -> String {
    vendors
        .get(vendor_id)
        .map(str::to_string)
        .unwrap_or_else(|| env_wallet(env_name, fallback))
}

fn build_sample_dataset(vendors: &VendorRegistry, max_auto_amount: i128) -> SampleDataset {
    let acme_wallet = sample_wallet(
        vendors,
        "acme analytics",
        "DOPPEL_ACME_WALLET",
        DEFAULT_SAMPLE_ACME_WALLET,
    );
    let northwind_wallet = sample_wallet(
        vendors,
        "northwind supply",
        "DOPPEL_NORTHWIND_WALLET",
        DEFAULT_SAMPLE_NORTHWIND_WALLET,
    );
    let dashboard_items = vec![
        "Monthly dashboard subscription".to_string(),
        "Data export add-on".to_string(),
    ];
    let above_cap_amount = max_auto_amount.saturating_add(5_000_000);

    SampleDataset {
        history: Invoice {
            vendor: "Acme Analytics Ltd.".to_string(),
            number: "SAMPLE-0001".to_string(),
            amount: 1_180_000,
            issued_day: 20750,
            items: dashboard_items.clone(),
            wallet: acme_wallet.clone(),
        },
        clean: Invoice {
            vendor: "Acme Analytics Ltd.".to_string(),
            number: "SAMPLE-0002".to_string(),
            amount: 1_340_000,
            issued_day: 20725,
            items: vec![
                "Monthly dashboard subscription".to_string(),
                "Priority support add-on".to_string(),
            ],
            wallet: acme_wallet.clone(),
        },
        disguised: Invoice {
            vendor: "Acme Analytcs LLC".to_string(),
            number: "sample_0001".to_string(),
            amount: 1_180_000,
            issued_day: 20765,
            items: dashboard_items,
            wallet: acme_wallet,
        },
        above_cap: Invoice {
            vendor: "Northwind Supply".to_string(),
            number: "SAMPLE-0101".to_string(),
            amount: above_cap_amount,
            issued_day: 20900,
            items: vec![
                "Warehouse shelving".to_string(),
                "Safety gloves".to_string(),
            ],
            wallet: northwind_wallet,
        },
    }
}

fn build_sample_payload(
    dataset: &SampleDataset,
    vendors: &VendorRegistry,
    history: &[Invoice],
    pending: &PendingMap,
) -> Vec<Value> {
    let specs = [
        (
            "clean",
            "Clean invoice",
            "Clear",
            &dataset.clean,
            "Passes vendor, wallet, and history checks; under the cap it pays automatically.",
        ),
        (
            "disguised",
            "Disguised duplicate",
            "Hold",
            &dataset.disguised,
            "Matches the seeded sample paid invoice by normalized invoice number and is held for approval.",
        ),
        (
            "above_cap",
            "Above-cap invoice",
            "Hold",
            &dataset.above_cap,
            "The matcher clears it, but the amount is above the auto-pay cap, so escrow holds it for approval.",
        ),
    ];

    specs
        .into_iter()
        .map(|(key, title, expected, invoice, description)| {
            let hash = invoice_hash_hex(invoice);
            let status = if pending.contains_key(&hash) {
                "Held"
            } else if history
                .iter()
                .any(|existing| invoice_hash_hex(existing) == hash)
            {
                "Paid"
            } else {
                "Ready"
            };
            json!({
                "key": key,
                "title": title,
                "expected": expected,
                "description": description,
                "invoice": invoice,
                "hash": hash,
                "vendor_id": vendors.resolve(invoice).map(|found| found.vendor_id),
                "status": status,
            })
        })
        .collect()
}

fn read_request(reader: &mut BufReader<&mut TcpStream>) -> Result<Option<Request>> {
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(None);
    }
    let parts: Vec<&str> = request_line
        .trim_end_matches(['\r', '\n'])
        .split_whitespace()
        .collect();
    if parts.len() < 2 {
        bail!("malformed request line");
    }
    let method = parts[0].to_ascii_uppercase();
    let target = parts[1];
    let path = target.split('?').next().unwrap_or("/").to_string();

    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            bail!("connection closed before end of headers");
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| anyhow!("malformed header line"))?;
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
    }

    let content_length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .map(|(_, value)| {
            value
                .parse::<usize>()
                .context("invalid Content-Length header")
        })
        .transpose()?;

    let length = match (method.as_str(), content_length) {
        ("POST", Some(length)) => length,
        ("POST", None) => bail!("POST requests require Content-Length"),
        (_, Some(length)) => length,
        (_, None) => 0,
    };
    if length > MAX_BODY_BYTES {
        bail!("request body exceeds {} bytes", MAX_BODY_BYTES);
    }

    let mut body = vec![0u8; length];
    if length > 0 {
        reader.read_exact(&mut body)?;
    }

    Ok(Some(Request {
        method,
        path,
        headers,
        body,
    }))
}

fn write_response(stream: &mut TcpStream, response: &Response) -> Result<()> {
    let reason = match response.status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        415 => "Unsupported Media Type",
        _ => "Internal Server Error",
    };
    let headers = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'\r\n\r\n",
        response.status,
        reason,
        response.content_type,
        response.body.len()
    );
    stream.write_all(headers.as_bytes())?;
    if response.status != 204 {
        stream.write_all(&response.body)?;
    }
    stream.flush()?;
    Ok(())
}

fn host_allowed(host: &str, port: u16) -> bool {
    host.eq_ignore_ascii_case(&format!("127.0.0.1:{port}"))
        || host.eq_ignore_ascii_case(&format!("localhost:{port}"))
}

fn origin_allowed(origin: &str, port: u16) -> bool {
    origin.eq_ignore_ascii_case(&format!("http://127.0.0.1:{port}"))
        || origin.eq_ignore_ascii_case(&format!("http://localhost:{port}"))
}

fn parse_invoice_body(body: &[u8]) -> ApiResult<Invoice> {
    let invoice: Invoice = serde_json::from_slice(body)
        .map_err(|error| ApiError::bad(format!("Invalid invoice JSON: {error}")))?;
    if invoice.vendor.trim().is_empty() {
        return Err(ApiError::bad("Vendor name is required."));
    }
    if invoice.number.trim().is_empty() {
        return Err(ApiError::bad("Invoice number is required."));
    }
    if invoice.amount <= 0 {
        return Err(ApiError::bad(
            "Amount must be a positive integer number of stroops.",
        ));
    }
    if invoice.wallet.trim().is_empty() {
        return Err(ApiError::bad("Payout wallet is required."));
    }
    Ok(invoice)
}

fn parse_hash_body(body: &[u8]) -> ApiResult<String> {
    #[derive(Deserialize)]
    struct HashBody {
        hash: String,
    }

    let body: HashBody = serde_json::from_slice(body)
        .map_err(|error| ApiError::bad(format!("Invalid hash body: {error}")))?;
    let hash = body.hash.trim().to_ascii_lowercase();
    if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ApiError::bad(
            "Invoice hash must be a 64-character hexadecimal string.",
        ));
    }
    Ok(hash)
}

fn pending_invoice_list(pending: &PendingMap) -> Vec<Invoice> {
    pending
        .values()
        .map(|entry| entry.invoice.clone())
        .collect()
}

fn build_check_payload(
    invoice: &Invoice,
    decision: &Decision,
    history: &[Invoice],
    pending_invoices: &[Invoice],
    vendors: &VendorRegistry,
) -> Value {
    let mut reasons_payload = Vec::new();
    let mut comparisons = Vec::new();

    for reason in &decision.reasons {
        let related = reason.related_invoice.and_then(|index| {
            if let Some(earlier) = history.get(index) {
                Some(("paid_history", "Paid history", earlier))
            } else {
                let pending_index = index.checked_sub(history.len())?;
                pending_invoices
                    .get(pending_index)
                    .map(|earlier| ("pending", "Pending held invoice", earlier))
            }
        });

        let plain = plain_reason(
            reason,
            invoice,
            related.map(|(_, _, earlier)| earlier),
            vendors,
        );
        reasons_payload.push(json!({
            "code": reason.code,
            "plain": plain,
        }));

        if let Some((source, source_label, earlier)) = related {
            let similarity = item_similarity(&invoice.items, &earlier.items);
            comparisons.push(json!({
                "source": source,
                "source_label": source_label,
                "reason_code": reason.code,
                "days_apart": invoice.issued_day.abs_diff(earlier.issued_day),
                "item_similarity": (similarity * 100.0).round() / 100.0,
                "invoice": earlier,
            }));
        }
    }

    json!({
        "verdict": if decision.is_hold() { "Hold" } else { "Clear" },
        "is_hold": decision.is_hold(),
        "vendor_id": vendors.resolve(invoice).map(|found| found.vendor_id),
        "invoice": invoice,
        "reasons": reasons_payload,
        "comparisons": comparisons,
    })
}

fn plain_reason(
    reason: &Reason,
    invoice: &Invoice,
    earlier: Option<&Invoice>,
    vendors: &VendorRegistry,
) -> String {
    match reason.code.as_str() {
        "vendor_not_registered" => format!(
            "No registered vendor matches the name \"{}\". The wallet on the invoice is not used to identify vendors; register this vendor before paying.",
            invoice.vendor
        ),
        "wallet_mismatch" => match vendors.resolve(invoice) {
            Some(found) => format!(
                "The vendor name matches \"{}\", but the invoice asks to pay wallet {}. The registered wallet for this vendor is {}. Verify the payee before paying.",
                found.vendor_id,
                display_wallet(&invoice.wallet),
                found.wallet
            ),
            None => format!(
                "The invoice wallet {} does not match the vendor's registered wallet. Verify the payee before paying.",
                display_wallet(&invoice.wallet)
            ),
        },
        "duplicate_number" => match earlier {
            Some(earlier) => format!(
                "Same vendor as \"{}\" and invoice number \"{}\" normalizes to {}, which matches earlier invoice \"{}\" issued day {}. This looks like the same bill sent twice.",
                earlier.vendor,
                invoice.number,
                normalize_number(&invoice.number),
                earlier.number,
                earlier.issued_day
            ),
            None => "This invoice number matches an earlier invoice from the same vendor.".to_string(),
        },
        "similar_recent_invoice" => match earlier {
            Some(earlier) => {
                let overlap = (item_similarity(&invoice.items, &earlier.items) * 100.0).round() as i64;
                let days = invoice.issued_day.abs_diff(earlier.issued_day);
                let amount_text = if invoice.amount == earlier.amount {
                    format!("same amount ({} stroops)", invoice.amount)
                } else {
                    format!(
                        "amount {} stroops within tolerance of earlier amount {} stroops",
                        invoice.amount, earlier.amount
                    )
                };
                format!(
                    "Looks like earlier invoice \"{}\" from \"{}\": {}, about {}% overlapping line items, and issued only {} day(s) apart.",
                    earlier.number, earlier.vendor, amount_text, overlap, days
                )
            }
            None => "This invoice looks similar to an earlier invoice from the same vendor."
                .to_string(),
        },
        _ => reason.message.clone(),
    }
}

fn display_wallet(wallet: &str) -> &str {
    if wallet.is_empty() {
        "<empty>"
    } else {
        wallet
    }
}

fn parse_csv_rows(input: &str) -> Result<Vec<Vec<String>>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else {
            match ch {
                '"' if field.is_empty() => in_quotes = true,
                ',' => row.push(std::mem::take(&mut field)),
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                _ => field.push(ch),
            }
        }
    }

    if in_quotes {
        bail!("CSV has an unterminated quoted field");
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.retain(|row| row.iter().any(|cell| !cell.trim().is_empty()));
    Ok(rows)
}

fn parse_items(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('[') {
        if let Ok(Value::Array(values)) = serde_json::from_str::<Value>(trimmed) {
            return values
                .into_iter()
                .filter_map(|value| {
                    value
                        .as_str()
                        .map(|item| item.trim().to_string())
                        .filter(|item| !item.is_empty())
                })
                .collect();
        }
    }
    trimmed
        .split([';', '|'])
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

fn csv_cell<'a>(row: &'a [String], index: usize, name: &str, row_number: usize) -> Result<&'a str> {
    row.get(index)
        .map(String::as_str)
        .ok_or_else(|| anyhow!("CSV row {row_number} is missing column \"{name}\""))
}

fn parse_history_csv(csv: &str) -> Result<Vec<Invoice>> {
    let rows = parse_csv_rows(csv)?;
    if rows.is_empty() {
        bail!("CSV file is empty");
    }

    let header: Vec<String> = rows[0]
        .iter()
        .map(|cell| cell.trim().to_ascii_lowercase().replace([' ', '-'], "_"))
        .collect();

    let find = |name: &str| -> Result<usize> {
        header.iter().position(|column| column == name).ok_or_else(|| {
            anyhow!(
                "CSV header is missing required column \"{name}\". Header must include vendor, number, amount, issued_day, wallet; items is optional."
            )
        })
    };
    let vendor_idx = find("vendor")?;
    let number_idx = find("number")?;
    let amount_idx = find("amount")?;
    let day_idx = find("issued_day")?;
    let wallet_idx = find("wallet")?;
    let items_idx = header.iter().position(|column| column == "items");

    let mut invoices = Vec::new();
    for (row_index, row) in rows.iter().enumerate().skip(1) {
        let row_number = row_index + 1;
        let vendor = csv_cell(row, vendor_idx, "vendor", row_number)?
            .trim()
            .to_string();
        let number = csv_cell(row, number_idx, "number", row_number)?
            .trim()
            .to_string();
        let wallet = csv_cell(row, wallet_idx, "wallet", row_number)?
            .trim()
            .to_string();
        if vendor.is_empty() {
            bail!("CSV row {row_number}: vendor is required");
        }
        if number.is_empty() {
            bail!("CSV row {row_number}: number is required");
        }
        if wallet.is_empty() {
            bail!("CSV row {row_number}: wallet is required");
        }

        let amount_text = csv_cell(row, amount_idx, "amount", row_number)?.trim();
        let amount: i128 = amount_text.parse().with_context(|| {
            format!(
                "CSV row {row_number}: amount must be a positive whole number of stroops, got \"{amount_text}\""
            )
        })?;
        if amount <= 0 {
            bail!("CSV row {row_number}: amount must be greater than zero");
        }

        let day_text = csv_cell(row, day_idx, "issued_day", row_number)?.trim();
        let issued_day: u32 = day_text.parse().with_context(|| {
            format!(
                "CSV row {row_number}: issued_day must be a non-negative whole number, got \"{day_text}\""
            )
        })?;

        let items = items_idx
            .map(|index| {
                row.get(index)
                    .map(|value| parse_items(value))
                    .unwrap_or_default()
            })
            .unwrap_or_default();

        invoices.push(Invoice {
            vendor,
            number,
            amount,
            issued_day,
            items,
            wallet,
        });
    }

    Ok(invoices)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_only_local_host_and_origin() {
        assert!(host_allowed("127.0.0.1:8787", 8787));
        assert!(host_allowed("localhost:8787", 8787));
        assert!(!host_allowed("evil.example:8787", 8787));
        assert!(!host_allowed("127.0.0.1:9999", 8787));
        assert!(origin_allowed("http://127.0.0.1:8787", 8787));
        assert!(origin_allowed("http://localhost:8787", 8787));
        assert!(!origin_allowed("http://evil.example:8787", 8787));
        assert!(!origin_allowed("null", 8787));
    }

    #[test]
    fn parses_csv_history_with_quotes_and_semicolon_items() {
        let csv = "vendor,number,amount,issued_day,items,wallet\n\"Acme Analytics Ltd.\",INV-9001,1250000,20780,\"Monthly dashboard subscription;Data export add-on\",GACME\n";
        let invoices = parse_history_csv(csv).unwrap();
        assert_eq!(invoices.len(), 1);
        let invoice = &invoices[0];
        assert_eq!(invoice.vendor, "Acme Analytics Ltd.");
        assert_eq!(invoice.number, "INV-9001");
        assert_eq!(invoice.amount, 1_250_000);
        assert_eq!(invoice.issued_day, 20780);
        assert_eq!(
            invoice.items,
            vec![
                "Monthly dashboard subscription".to_string(),
                "Data export add-on".to_string()
            ]
        );
        assert_eq!(invoice.wallet, "GACME");
    }

    #[test]
    fn parses_csv_with_reordered_columns_and_json_items() {
        let csv = "Wallet,issued_day,number,amount,vendor,items\nGACME,20780,INV-1,500,Acme,\"[\"\"Paper\"\",\"\"Ink\"\"]\"\n";
        let invoices = parse_history_csv(csv).unwrap();
        assert_eq!(invoices.len(), 1);
        assert_eq!(
            invoices[0].items,
            vec!["Paper".to_string(), "Ink".to_string()]
        );
        assert_eq!(invoices[0].amount, 500);
    }

    #[test]
    fn sample_dataset_covers_clean_duplicate_and_above_cap_cases() {
        let vendors = default_sample_vendors();
        let cap = 10_000_000;
        let dataset = build_sample_dataset(&vendors, cap);
        assert!(dataset.clean.amount <= cap);
        assert!(dataset.above_cap.amount > cap);

        let history = vec![dataset.history.clone()];
        let no_pending = PendingMap::new();
        let clean_decision = evaluate_invoice_with_policy(
            &dataset.clean,
            &history,
            &no_pending,
            &vendors,
            MatchPolicy::default(),
        );
        assert_eq!(clean_decision.verdict, doppel_matcher::Verdict::Clear);

        let disguised_decision = evaluate_invoice_with_policy(
            &dataset.disguised,
            &history,
            &no_pending,
            &vendors,
            MatchPolicy::default(),
        );
        assert_eq!(disguised_decision.verdict, doppel_matcher::Verdict::Hold);
        assert!(disguised_decision
            .reasons
            .iter()
            .any(|reason| reason.code == "duplicate_number"));

        let above_cap_decision = evaluate_invoice_with_policy(
            &dataset.above_cap,
            &history,
            &no_pending,
            &vendors,
            MatchPolicy::default(),
        );
        assert_eq!(above_cap_decision.verdict, doppel_matcher::Verdict::Clear);

        let mut pending = PendingMap::new();
        for invoice in [&dataset.disguised, &dataset.above_cap] {
            pending.insert(
                invoice_hash_hex(invoice),
                PendingEntry {
                    invoice: invoice.clone(),
                    vendor_id: vendors.resolve(invoice).unwrap().vendor_id,
                },
            );
        }
        let payload = build_sample_payload(&dataset, &vendors, &history, &pending);
        assert_eq!(payload.len(), 3);
        assert_eq!(payload[0]["key"], "clean");
        assert_eq!(payload[0]["status"], "Ready");
        assert_eq!(payload[1]["key"], "disguised");
        assert_eq!(payload[1]["status"], "Held");
        assert_eq!(payload[2]["key"], "above_cap");
        assert_eq!(payload[2]["status"], "Held");
    }

    #[test]
    fn rejects_csv_with_invalid_amount_or_missing_required_column() {
        let invalid_amount =
            "vendor,number,amount,issued_day,wallet\nAcme,INV-1,not-a-number,20780,GACME\n";
        let error = parse_history_csv(invalid_amount).unwrap_err().to_string();
        assert!(error.contains("row 2"));
        assert!(error.contains("amount"));

        let missing_wallet = "vendor,number,amount,issued_day\nAcme,INV-1,10,20780\n";
        let error = parse_history_csv(missing_wallet).unwrap_err().to_string();
        assert!(error.contains("wallet"));
    }
}
