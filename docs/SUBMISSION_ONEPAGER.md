# Doppel — Technical Submission Brief

**An accounts-payable safety layer for Stellar supplier payments.**  
Stellar Hacks: Full Orbit · Stellar Testnet prototype · MIT License  
Repository: <https://github.com/Timosdev99/doppel-stellar>

## The Problem

Stellar makes supplier payments fast, cheap, and final. That finality is also the risk: a mistaken, duplicated, or manipulated invoice can move money before anyone notices. Accounts-payable teams face a recurring set of failure modes:

- A vendor is paid twice because a resent invoice is slightly disguised: `INV-0042` becomes `inv_42`, or `Acme Analytics Ltd.` becomes `Acme Analytcs LLC`.
- A genuine-looking invoice asks for a payout wallet that does not match the vendor record.
- A high-value invoice exceeds the amount a system should auto-pay without human approval.
- An approval workflow lives in the same off-chain service that submits payments, so a compromised operator can bypass the check.

Existing approaches leave a gap. Exact-hash duplicate checks miss normalized and misspelled variants. Static allowlists protect the payee wallet but do not inspect invoice history. Fully manual approval does not scale and leaves no on-chain audit trail. Pure on-chain validation cannot see private invoice contents or historical invoice context without putting sensitive business data on a public ledger.

Supplier payments need two layers working together: a deterministic, explainable risk check off-chain, and non-bypassable payment controls on-chain.

## What Doppel Is

Doppel is an accounts-payable safety layer for Stellar supplier payments. It evaluates each invoice against vendor records, paid history, and pending held invoices; clear invoices below the configured limit are paid automatically; suspicious or high-value invoices are held in Soroban escrow until an authorized approver releases or rejects them.

Four components ship together:

1. **`doppel-matcher`** — a deterministic Rust matching crate. It normalizes vendor names, invoice numbers, and line items; resolves vendors by name; detects duplicate, near-duplicate, wallet, and registration risks; and computes the canonical SHA-256 invoice hash.

2. **Soroban escrow contract** — `contracts/escrow`, a `no_std` Rust contract with separate operator and approver roles, an on-chain vendor wallet registry, a per-invoice auto-pay cap, duplicate-hash protection, `Held`/`Paid`/`Rejected` states, events, and TTL extension. Payees are always read from the on-chain registry, never trusted from invoice input.

3. **`doppel` CLI** — one Rust binary exposing `check`, `pay`, `approve`, `reject`, `eval`, and `serve`. It runs the same matcher and calls the escrow contract through the Stellar CLI. On-chain status is authoritative: local history only advances after the contract reports `Paid`, and held state is only recorded after it reports `Held`.

4. **Local operations dashboard** — `doppel serve` serves an embedded single-page UI from the Rust binary. It shows live metrics, a dynamic payment-safety flow, sample scenarios, held approval cases with plain-language reasons and side-by-side invoice comparisons, recent paid history, CSV import, and transaction links. Signing stays in the server-side Stellar CLI; secret keys never enter the browser.

## What Doppel Is Not

- **Not a custodian or wallet.** It does not store or transmit private keys. Signing uses local Stellar CLI identities; the browser only talks to the local Rust server.
- **Not a production payment processor.** This is a local testnet prototype with file-based state, no user authentication, and a convenient demo shortcut where one local operator holds both roles.
- **Not a machine-learning fraud model.** Detection is deterministic and rule-based so every hold has a raw reason code and a plain-language explanation.
- **Not a full ERP, OCR, or invoicing suite.** Invoices enter as JSON, CSV history imports, or dashboard form submissions.
- **Not an on-chain invoice archive.** The contract stores only the invoice hash, vendor ID, amount, status, and events. Invoice contents and line items remain off-chain.
- **Not a claim about production fraud rates.** The 44-case evaluation set is synthetic and created for this project.

## Proof: Real Testnet Transactions

Every transaction below comes from the pinned Stellar Testnet verification run recorded in `README.md` (`2026-12-29`, Stellar CLI `30.1.0`). No simulated chain state. The contract is live and all transaction hashes resolve on Testnet Horizon.

- **Escrow contract:** [`CDGU5BBB6F5KGTH6ZBQZFAZONEE3I5A4YODSS2IX3C3DCRFHVEMHCTS3`](https://stellar.expert/explorer/testnet/contract/CDGU5BBB6F5KGTH6ZBQZFAZONEE3I5A4YODSS2IX3C3DCRFHVEMHCTS3)
- **Native XLM SAC:** `CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC`
- **Wasm hash:** `2b6cb8e25ef3cb2205da404d4d7446527bd977b49a4ae5e40cd2f79c4dc48f88`

| Action | What It Proves | Transaction |
| --- | --- | --- |
| Deploy escrow contract | Roles, token, and auto-pay cap initialized on-chain | [`d2e0231e…3fe32a`](https://stellar.expert/explorer/testnet/tx/d2e0231e9b70224be220b983a62180157721cf999fe5155829ce7b5a6a3fe32a) |
| Seed contract with 10 XLM | Contract funded for supplier settlement | [`a76ce0c1…3226b1`](https://stellar.expert/explorer/testnet/tx/a76ce0c1e6db4da97c535461e164baa7dafc638cfd9a99afb60e29d22e3226b1) |
| Register `acme analytics` | Approver updates on-chain vendor wallet registry | [`25147f79…c780f7`](https://stellar.expert/explorer/testnet/tx/25147f79559b7d2db9f6b3030f3464de28b623354756338860293b73cac780f7) |
| Register `northwind supply` | Second supplier wallet registered on-chain | [`ab448451…4235c4`](https://stellar.expert/explorer/testnet/tx/ab4484517bb2ca2e32d0ac2a48bf6843d4f8309f5e9af046353e6215e64235c4) |
| Clean Acme invoice paid | Clear invoice under cap settles automatically | [`367e417f…105774`](https://stellar.expert/explorer/testnet/tx/367e417f7479737d0feb0f6cbef41a465511239c293deef061a6a521be105774) |
| Disguised duplicate held | Fuzzy matcher catches normalized duplicate; no funds move | [`139c60ab…40dd48`](https://stellar.expert/explorer/testnet/tx/139c60ab0880fb7a0072787908cd1bbabc611e2805db7bfb0e6959886740dd48) |
| Held duplicate rejected | Approver rejects held invoice; status becomes `Rejected` | [`ce67cdfe…b33aed`](https://stellar.expert/explorer/testnet/tx/ce67cdfeb6de8c1b50e421128470d18e43b1a9a584d2afff859de06774b33aed) |
| Genuine Northwind invoice paid | Legitimate new invoice settles to registered wallet | [`7f3a2485…f9efe6`](https://stellar.expert/explorer/testnet/tx/7f3a2485561a27a6ce7519909dc45c7d2c53302af2538d87d06d0cf753f9efe6) |
| Above-cap invoice held | Contract enforces cap independently of matcher | [`1a76edf5…4fe169`](https://stellar.expert/explorer/testnet/tx/1a76edf52ec24e82faea1551107b32002af09416382a93153e66d985704fe169) |
| Above-cap invoice approved | Approver releases held payment; status becomes `Paid` | [`b2427851…7ea8eb`](https://stellar.expert/explorer/testnet/tx/b2427851003cd7b6e8ad8c4ba65f62c95fa5a96e6d8ad579e5342a404a7ea8eb) |

The sequence is verifiable end to end: setup, vendor registration, automatic payment, hold on a disguised duplicate, rejection, a legitimate payment, a cap-triggered hold, and approval. `scripts/demo.sh` reproduces the full flow on a fresh contract and prints a final summary with balances and links.

## How Doppel Works

### Invoice lifecycle

```text
invoice JSON
  → normalize and evaluate against paid history + pending held invoices
  → Clear: submit(hold = false) to Soroban escrow
      → amount ≤ cap: pay registered vendor wallet → Paid
      → amount > cap: store Held
  → Hold: submit(hold = true) → store Held
  → approver approve → Paid
  → approver reject  → Rejected
```

The contract is the source of truth for final status. A rejected invoice is removed from local pending state and no longer participates in matching; an approved invoice moves into paid history.

### Deterministic matching

Vendor identity comes from the invoice vendor name, never from the payout wallet. Vendor names are lowercased, split on non-alphanumeric characters, stripped of trailing legal suffixes (`ltd`, `limited`, `inc`, `llc`, `plc`, `co`), and joined with single spaces. Resolution uses an exact normalized match first, then Jaro-Winkler similarity at `>= 0.90`.

Invoice numbers are uppercased, stripped of non-alphanumerics, and have leading zeros removed from each digit run. Item descriptions are lowercased and normalized; similarity is the maximum of item-set Jaccard and token-set Jaccard, so reordered or reworded line items still match deterministically without an LLM.

An invoice is **`Hold`** if any rule fires:

| Reason code | Rule |
| --- | --- |
| `vendor_not_registered` | Vendor name cannot be resolved to a registered vendor ID |
| `wallet_mismatch` | Resolved vendor’s invoice wallet differs from its registered wallet |
| `duplicate_number` | Same vendor and normalized number as a paid or pending invoice |
| `similar_recent_invoice` | Same vendor, amount within tolerance, item similarity `>= 0.60`, and date gap within the configured window (default 14 days) |

Both paid history and pending held invoices are scanned. `duplicate_number` takes precedence for a matched pair and suppresses the similarity check for that pair. A `Clear` verdict requires zero reasons. Amount tolerance defaults to 100 bps (1%, capped at 100) and only contributes together with same vendor, similar items, and the date window. Policy is configurable per process with `DOPPEL_DATE_WINDOW_DAYS` (14 default, 35 for subscription cadence, 45 for monthly bills) and `DOPPEL_AMOUNT_TOLERANCE_BPS`; the source evaluation stays at 44/44 specifically because it does not globally raise the date window. Every hold exposes its reason codes plus plain-language explanations and side-by-side field comparisons in the dashboard.

### Canonical invoice hash

Invoices are identified by SHA-256 over a length-framed byte string using the fields exactly as received:

```text
vendor:<byte-length>:<vendor-as-received>\n
number:<byte-length>:<number-as-received>\n
amount:<byte-length>:<amount-decimal-string>\n
issued_day:<byte-length>:<issued-day-decimal-string>\n
wallet:<byte-length>:<wallet-as-received>\n
```

The framing avoids ambiguous concatenation, and hashing the unnormalized input means the contract outcome depends on exactly the invoice submitted. Inclusion of `wallet` prevents an attacker from occupying the genuine invoice hash with a fake payout wallet. The hash implementation is shared by the matcher, CLI, and server.

### Soroban escrow contract

The contract exposes six functions:

```text
__constructor(operator, approver, token, max_auto_amount)
set_vendor_wallet(vendor_id, wallet)          // approver only
submit(invoice_hash, vendor_id, amount, hold) // operator only
approve(invoice_hash)                         // approver only, Held only
reject(invoice_hash)                          // approver only, Held only
status(invoice_hash) -> Missing | Held | Paid | Rejected
```

Key invariants:

- The constructor rejects equal operator and approver addresses and non-positive caps.
- `submit` requires a positive amount and a non-empty vendor ID, and rejects any already-known invoice hash.
- If `hold = true` or `amount > max_auto_amount`, the contract stores `Held` without transferring funds.
- Otherwise, `submit` requires a registered vendor wallet, marks `Paid`, and transfers from the contract’s token balance to the registered wallet.
- `approve` re-checks the vendor registry and pays the wallet currently registered on-chain; it never uses an invoice-supplied wallet.
- `reject` marks the invoice `Rejected` and moves no funds.
- Persistent vendor and invoice entries are extended using TTL threshold `17,280` and extension target `518,400` ledgers.
- Events `vend_set`, `inv_held`, `inv_paid`, and `inv_rej` make all critical transitions auditable.
- Errors are explicit: `InvalidConfig=1`, `VendorNotRegistered=2`, `DuplicateInvoice=3`, `InvalidAmount=4`, `InvoiceNotFound=5`, `NotHeld=6`, `InvalidVendorId=7`.

The demo token is the native XLM Stellar Asset Contract, but the constructor accepts any SAC address. The same state machine supports stablecoin settlement without changing the contract logic.

### Dashboard workspace

The embedded dashboard exposes the full operating workflow:

- **Summary metrics:** Held for review, Paid today, Blocked duplicates, and Network.
- **Dynamic safety flow:** Invoice received → Risk checked → Payment decision → Settled, updating as checks, payments, holds, and approvals occur.
- **Sample scenarios:** Clean invoice, disguised duplicate, and above-cap invoice cards with **Try scenario**, which seeds sample history if needed, fills the form, and runs the check.
- **Held payments requiring action:** Approval cards show vendor, amount, **Held because:** bullets, related invoice, recommended action, and **Reject payment** / **Approve payment** actions.
- **Recent paid history:** Local ledger view with full History tab and CSV import.
- **Tabs:** Overview, Check & pay, Held, History, and Vendors.

The dashboard has a matching local JSON API: `/api/state`, `/api/check`, `/api/sample-data`, `/api/pay`, `/api/approve`, `/api/reject`, and `/api/import-csv`. Pending case payloads include computed reasons and comparison data so approval cards are self-contained.

## Architecture Decisions That Matter

### Defense in depth: off-chain matcher plus on-chain enforcement

Running the fuzzy matcher on-chain would put invoice details and matching logic in a public, high-cost execution environment. Doppel instead runs the matcher off-chain and puts independent guarantees in the escrow contract: role authorization, registered payees, duplicate-hash rejection, per-invoice auto-pay cap, and held-state enforcement.

The deliberate trade-off is documented: the contract trusts the operator’s `hold` flag. A compromised operator could pass `hold = false` for a disguised invoice the matcher would have held. Even then, the contract still enforces the auto-pay cap, requires a registered payee wallet, and blocks duplicate hashes. This is a prototype boundary, not a claim of full Byzantine protection.

### Name-only vendor identity, separate wallet verification

Using the invoice wallet to identify a vendor would let an attacker submit a vendor’s name with an attacker-controlled address and be paid. Doppel resolves vendor identity by normalized name only, then checks the invoice wallet against the separately registered wallet. The same canonical vendor ID maps to a wallet in `data/vendors.json` and in the contract’s on-chain registry; the local registry decides the verdict and vendor ID, while the contract decides who can be paid.

### Separate roles and explicit testnet actions

The escrow contract requires `operator` authorization for submissions and `approver` authorization for vendor registration and held-payment decisions. This prevents the party initiating payments from unilaterally releasing held funds. The local demo intentionally uses distinct identities but permits one local user to hold both keys for convenience; the dashboard and CLI label approve/reject actions as Stellar Testnet actions and confirm them before submission.

### On-chain status drives local state

Local `history.json` and `pending.json` are caches of the workflow, not the final authority. After submission, `pay` queries contract `status`: history is appended only for `Paid`, pending only for `Held`, and rejected entries are removed. `approve` and `reject` similarly reconcile local state after the contract call. This keeps the matcher’s view aligned with what actually happened on-chain.

### Deterministic and explainable by design

Every hold maps to an explicit reason code and a plain-language sentence. The dashboard can show the new invoice beside the earlier matched invoice and highlight differing fields. Unlike an opaque model, operators can audit why a payment stopped, and the 44-case synthetic evaluation can be rerun deterministically.

### Local-first security boundary

`doppel serve` embeds its HTML/CSS/JS in the Rust binary and binds only to `127.0.0.1`. It validates the `Host` header, requires a matching local `Origin` and `Content-Type: application/json` on POST requests, caps request bodies, and sends a restrictive Content-Security-Policy plus `nosniff`, `no-referrer`, and `no-store` headers. Signing happens in the server-side Stellar CLI. The server has no user authentication and must not be exposed to untrusted networks.

## Evaluation

The repository includes a synthetic labelled set of 44 invoices in `testdata/cases.json`. It covers disguised invoice numbers, misspelled vendors, legal-suffix changes, changed payout wallets, resubmitted invoices with new dates, exact duplicates, monthly bills outside the date window, equal-amount genuine invoices, unrelated vendors, threshold boundary cases, unregistered vendors, and combined signals.

| System | Accuracy | Catches | Misses | True clears | False alarms |
| --- | --- | --- | --- | --- | --- |
| Doppel fuzzy matcher | **44/44** | 28/28 | 0 | 16/16 | 0 |
| Exact-hash baseline | 18/44 | 2/28 | 26 | 16/16 | 0 |

An exact-hash baseline only catches identical invoices; it misses disguised numbers, spelling variants, and similar recent invoices. The evaluation set is small and synthetic, so these numbers demonstrate rule behavior and regression coverage, not production fraud performance.

## Technical Stack

| Component | Technology | Version / Notes |
| --- | --- | --- |
| Workspace | Rust, Cargo | Edition 2021 |
| Smart contract | Rust + Soroban SDK | `soroban-sdk 30.1.0`, `no_std` |
| Contract target | `wasm32v1-none` | Optimized 6,363-byte Wasm |
| Stellar tooling | Stellar CLI | Tested with `30.1.0` |
| Matcher | Rust crates | `strsim 0.11`, `sha2 0.10`, `hex 0.4` |
| CLI | Rust + Clap | Clap 4, `anyhow`, `serde_json` |
| Local server | Rust standard library | Embedded HTML/CSS/JS, no JS framework |
| Local state | JSON files | `vendors.json`, `history.json`, `pending.json` |
| Settlement asset | Stellar Asset Contract | Native XLM SAC on Testnet; token-agnostic |
| Tests | Rust test suites | 43 tests: 8 CLI/server, 14 contract, 21 matcher |

## Contract and Interface Conformance

Doppel’s externally observable behavior is deliberately small and explicit.

**Invoice JSON schema.** `amount` is an `i128` count of stroops serialized as a decimal string; `issued_day` is an integer day counter since the Unix epoch; `items` is a string array; `wallet` is a Stellar public key. The matcher and CSV importer share this representation. CSV requires `vendor, number, amount, issued_day, wallet` and accepts optional `items`; duplicate invoice hashes are skipped.

**Matching contract.** Same-vendor checks use normalized names, Jaro-Winkler `>= 0.90`, or the same resolved registry ID; wallets never establish identity. Suspicious matches scan paid history first and pending held invoices second, with `duplicate_number` precedence per earlier invoice.

**On-chain state machine.** Unknown hashes return `Missing`; a new hash transitions to `Held` or `Paid`; `Held` transitions to `Paid` or `Rejected`; `Paid` and `Rejected` are terminal for `approve` and `reject` (`NotHeld`). Duplicate submissions return `DuplicateInvoice`.

**Testnet actions.** Value-moving operations execute through `stellar contract invoke` using the operator identity for payments and the approver identity for vendor registration and held decisions. Human-facing failures map to actionable fixes for missing CLI, duplicate hashes, unregistered vendors, missing signers, unauthorized roles, and unreachable Testnet.

## What the Dashboard Shows

The Overview is built for an accounts-payable operator rather than a blockchain explorer:

- **Metrics:** held queue size, paid ledger count, duplicate-blocked count, and network.
- **Payment safety flow:** a four-step explanation of what has happened and what happens next.
- **Scenario cards:** clean, disguised-duplicate, and above-cap cases with one-click execution.
- **Held approval cards:** high-risk/high-value label, vendor and large amount, held reasons, related invoice, recommended action, raw invoice details, and confirmed Testnet reject/approve actions.
- **Recent history:** latest settled payments with “View all history” navigation.
- **Check & pay:** form entry, JSON upload, vendor wallet autofill, validation, and a verdict card with “Why was this held?”, side-by-side differences, and transaction links.
- **History and Vendors:** CSV import, paid ledger table, and registered vendor wallet registry.

## What’s Deployed

| Deliverable | Status |
| --- | --- |
| Escrow contract | Live on Stellar Testnet: `CDGU5BBB6F5KGTH6ZBQZFAZONEE3I5A4YODSS2IX3C3DCRFHVEMHCTS3` |
| Settlement asset | Native XLM SAC on Testnet: `CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC` |
| Pinned verification run | 10 setup and outcome transactions linked in README and this brief |
| Escrow contract tests | 14 passing tests |
| Matcher tests | 21 passing tests |
| CLI/server tests | 8 passing tests |
| Synthetic evaluation | 44/44 accuracy vs 18/44 exact-hash baseline |
| Local web dashboard | Embedded in `doppel serve`; dashboard-first UI with live API |
| Command-line tooling | `check`, `pay`, `approve`, `reject`, `eval`, and `serve` working |
| Deployment automation | `scripts/check-prerequisites.sh`, `scripts/deploy.sh`, `scripts/demo.sh` |
| Public production service | Not deployed — local Testnet prototype only |

## Roadmap (Post-Hackathon)

- **Production state and auth:** replace local JSON files with a durable database/indexed event store; add operator authentication, authorization, audit logging, and multi-user approval queues.
- **Stronger on-chain policy:** add total and time-window spend budgets, policy versioning/rotation, multi-approver thresholds, and optional commitments to matcher decisions so an operator cannot silently bypass holds.
- **Ingestion and integration:** ERP/accounting connectors, PDF/OCR ingestion, vendor portal, batch payments, and richer reconcile/idempotency controls.
- **Mainnet readiness:** external contract audit, key-management hardening, rate limits, monitoring/alerting, and stablecoin SAC support on mainnet.
- **Matcher expansion:** larger labelled datasets, calibration by vendor/industry, configurable thresholds per tenant, and operational feedback loops while keeping decisions explainable.

## Repository

```text
doppel-stellar/
├── crates/
│   ├── matcher/               # normalization, rules, policy, invoice hash, 21 tests
│   └── cli/
│       ├── src/main.rs        # check, pay, approve, reject, eval, serve
│       ├── src/serve.rs       # local HTTP API, sample mode, Stellar calls
│       └── src/serve.html     # embedded operations dashboard
├── contracts/
│   └── escrow/                # Soroban escrow contract + 14 tests
├── scripts/
│   ├── check-prerequisites.sh # environment verification
│   ├── deploy.sh              # build, deploy, seed, register vendors
│   └── demo.sh                # end-to-end testnet demo + final summary
├── testdata/cases.json        # 44-case synthetic evaluation set
├── docs/SUBMISSION_ONEPAGER.md
└── README.md
```

Verification commands:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run --quiet -p doppel-cli -- eval
./scripts/demo.sh
```

## License

MIT
