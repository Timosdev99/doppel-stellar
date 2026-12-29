# Doppel

**An accounts-payable safety layer for Stellar supplier payments.**

Doppel detects risky invoices, holds uncertain payments, and settles approved suppliers on Stellar. It evaluates invoices against vendor records and payment history, automatically pays clear invoices below a configured limit, and routes suspicious or high-value invoices into Soroban escrow for explicit approval or rejection.

This repository is a Stellar testnet prototype built from scratch for **Stellar Hacks: Full Orbit**.

- Repository: <https://github.com/Timosdev99/doppel-stellar>
- Evaluation data is **synthetic**, created for this project. No customer or real invoice data is included.
- License: [MIT](LICENSE)

## Why Doppel

Businesses moving supplier payments on Stellar gain speed and low cost, but a mistaken or manipulated invoice can still trigger an irreversible payment. Doppel adds a safety checkpoint before settlement: clear invoices below the configured limit are paid automatically, while suspicious or high-value invoices wait in Soroban escrow until an authorized approver releases or rejects them.

> Stellar moves the money quickly. Doppel makes sure the right payment is the one that moves.

## Why Stellar?

Doppel uses Stellar where blockchain adds the most value:

- Fast, low-cost supplier settlement
- Soroban-enforced payment states and per-invoice auto-pay caps
- On-chain vendor wallet allowlists
- Separate operator and approver authorization
- Auditable payment events
- Token-agnostic settlement through Stellar Asset Contracts, including stablecoins

## What works today

- Workspace with three Rust crates: `crates/matcher`, `crates/cli`, and `contracts/escrow`.
- Deterministic matcher with normalization, Jaro-Winkler vendor matching, token-aware item similarity, configurable amount tolerance and date window, duplicate-number rules, plus stable invoice hashing.
- CLI with `check`, `pay`, `approve`, `reject`, `eval`, and `serve` commands.
- Local web UI via `doppel serve`: dashboard-style payment operations view with live metrics, a dynamic Invoice received → Risk checked → Payment decision → Settled flow, one-click **Try scenario** sample cards, held approval cases with reasons and recommended actions, visible Local/Testnet/Held/Paid/Rejected badges, “Why was this held?” reason codes with side-by-side invoice comparisons, JSON upload, and CSV paid-history import.
- Soroban escrow contract with operator/approver roles, on-chain vendor wallet registry, per-invoice auto-pay cap, held/rejected/paid states, events, TTL extension, and duplicate-hash protection.
- One-command testnet demo: `./scripts/demo.sh` builds, deploys a fresh escrow contract, funds it, registers vendors, and runs both the reject and approve paths with on-chain balance assertions.
- Unit tests for the matcher, contract, and serve helpers, plus an end-to-end testnet run. See [Testnet deployment](#testnet-deployment).

## Quick start: one-command demo

Prerequisites:

- A recent stable Rust toolchain and `cargo`
- `wasm32v1-none` target: `rustup target add wasm32v1-none`
- Stellar CLI 30.x on `PATH` (tested with 30.1.0). The scripts also look in `$HOME/.local/bin`.
- Internet access to Stellar Testnet and Friendbot

Check every prerequisite first (it prints the exact fix for anything missing):

```bash
git clone https://github.com/Timosdev99/doppel-stellar.git
cd doppel-stellar
./scripts/check-prerequisites.sh
./scripts/demo.sh
```

`scripts/demo.sh` redeploys a fresh testnet contract on every run, so repeated runs are isolated. It prints the deployment summary, then demonstrates the flows below, then prints a **Final summary** with the contract ID, explorer link, what happened at each step, balance changes, and every transaction link. Failed commands print a suggested fix instead of only raw Stellar CLI output.

1. A clean Acme Analytics invoice is auto-paid, and Acme's token balance increases.
2. A disguised copy (`Acme Analytcs LLC`, number `inv_42`) is held by the matcher; no funds move.
3. The approver rejects the held duplicate; its on-chain status becomes `Rejected`.
4. A genuine new Northwind Supply invoice is auto-paid.
5. An invoice above the auto-pay cap is held by the contract and released by the approver; its status becomes `Paid`.

Artifacts created at runtime (all gitignored):

- `.env`: network, contract ID, token ID, identity names, vendor wallet addresses, cap.
- `data/vendors.json`: local vendor registry used by the matcher.
- `data/history.json`: paid invoice history used by the matcher.
- `data/pending.json`: locally held invoices awaiting approve/reject.
- `data/demo/`: generated demo invoice JSON files.
- `data/deploy.log`: full deployment transcript, including transaction links.

To deploy without running the demo:

```bash
./scripts/deploy.sh
```

The scripts create and Friendbot-fund identities `doppel-operator`, `doppel-approver`, `doppel-acme`, and `doppel-northwind` if they do not already exist. Private keys stay in the local Stellar CLI config directory and are never written to the repository.

## Run the local web app from a fresh clone

This is the complete setup from a fresh clone to the browser UI at `http://127.0.0.1:8787`.

Prerequisites:

- A recent stable Rust toolchain and `cargo`
- The `wasm32v1-none` target: `rustup target add wasm32v1-none`
- Stellar CLI 30.x (tested with 30.1.0)
- Internet access to Stellar Testnet and Friendbot

1. Clone the repository and enter it:

   ```bash
   git clone https://github.com/Timosdev99/doppel-stellar.git
   cd doppel-stellar
   ```

2. Make sure the server can run the Stellar CLI. The deployment scripts automatically check `$HOME/.local/bin`, but `doppel serve` uses the `PATH` of the shell that launches it (or `STELLAR_BIN`):

   ```bash
   export PATH="$HOME/.local/bin:$PATH"
   command -v stellar
   ```

   `command -v stellar` must print a path. If your CLI is installed somewhere else, export the containing directory on `PATH`, or add `STELLAR_BIN=/absolute/path/to/stellar` to `.env` after deployment.

3. Deploy the escrow contract and prepare local demo state:

   ```bash
   ./scripts/demo.sh
   ```

   This creates/funds the testnet identities, builds and deploys a fresh contract, writes `.env`, `data/vendors.json`, `data/history.json`, and `data/pending.json`, and runs the CLI demo (leaving demo paid history for the web UI examples). You can run `./scripts/check-prerequisites.sh` first to verify Rust, the wasm target, Stellar CLI, and testnet access. If you only want to deploy without seeding demo history, run `./scripts/deploy.sh` instead.

4. Load `.env` and start the local web server:

   ```bash
   set -a
   source .env
   set +a
   cargo run --quiet -p doppel-cli -- serve
   ```

   Open <http://127.0.0.1:8787> in your browser. Stop the server with `Ctrl+C`. To run it again later from the repository root, repeat this step; use `--port 9000` (or set `DOPPEL_SERVE_PORT=9000` in `.env`) if port `8787` is busy.

5. In the web UI, use **Try scenario** on a sample card (or **Load sample data**) to load the clean, disguised-duplicate, and above-cap scenarios without editing JSON. A successful testnet payment or approve/reject action shows a status badge and a transaction link on Stellar Expert.

If the UI reports `Stellar CLI not found ('stellar')`, the server did not inherit `stellar` on `PATH`. Run `command -v stellar` in the shell that starts `doppel serve`; if it prints nothing but `$HOME/.local/bin/stellar` exists, export `$HOME/.local/bin` on `PATH` or add `STELLAR_BIN=$HOME/.local/bin/stellar` to `.env`, then restart the server. Other failures are mapped to the next fix, for example duplicate invoice hash, unregistered vendor, missing signer identity, unauthorized role, or unreachable testnet.

## Test with your own data

`eval` and `scripts/demo.sh` use synthetic/sample data. The normal `check`, `serve`, and `pay` paths read the local files you provide, so you can test with your own invoices and vendor registry. Use test or anonymized data: Stellar Testnet is public and local `data/*.json` files are stored in plain text.

### Check without testnet

Create:

- `my_vendors.json`: vendor ID to wallet mapping, for example `{"your vendor": "G..."}`.
- `my_history.json`: JSON array of prior paid invoices, using the same schema as the invoice format above.
- `my_invoice.json`: the invoice you want to check.

Example invoice:

```json
{
  "vendor": "Your Vendor LLC",
  "number": "INV-1001",
  "amount": "12500000",
  "issued_day": 20795,
  "items": ["Consulting", "Support"],
  "wallet": "G..."
}
```

Replace `G...` with your wallet public key. `amount` is in stroops (`1 XLM = 10000000`) and `issued_day` is days since 1970-01-01; the web UI converts XLM and calendar dates automatically. Run the matcher with:

```bash
DOPPEL_HISTORY=my_history.json \
DOPPEL_VENDORS=my_vendors.json \
DOPPEL_PENDING=my_pending.json \
cargo run --quiet -p doppel-cli -- check my_invoice.json
```

In the web UI, replace `data/history.json` and `data/vendors.json`, or import your own paid invoices from the `History` tab CSV importer. A fresh `./scripts/deploy.sh` creates empty `data/history.json` and `data/pending.json`.

### Pay on testnet with your own vendor

A demo deployment registers only `acme analytics` and `northwind supply`. To test your own vendor, deploy a fresh contract first:

```bash
./scripts/deploy.sh

set -a
source .env
set +a
```

Generate a funded testnet wallet identity and register it as a vendor on the contract:

```bash
stellar keys generate my-vendor --network testnet --fund
MY_WALLET="$(stellar keys address my-vendor)"

stellar contract invoke \
  --id "$DOPPEL_CONTRACT_ID" \
  --source-account "$DOPPEL_APPROVER" \
  --network "$STELLAR_NETWORK" \
  -- \
  set_vendor_wallet \
  --vendor_id "your vendor" \
  --wallet "$MY_WALLET"
```

Then add the same mapping to `data/vendors.json`:

```json
{"your vendor": "G..."}
```

Replace `G...` with `$MY_WALLET`. Keep the local and on-chain mappings in sync: the local registry decides the verdict and vendor ID, while the contract uses the on-chain registry to pay. Start the app with `doppel serve`; the deployment seeds the contract with 10 XLM and a default per-invoice auto-pay cap of 1 XLM (`DOPPEL_MAX_AUTO_AMOUNT=10000000`). Clean invoices under the cap pay automatically; duplicate/wallet-mismatch invoices and amounts above the cap go to `Held` for Approve/Reject.

## How Doppel works

### System architecture

```mermaid
flowchart LR
    subgraph Local["Local machine"]
        direction TB

        CLI["CLI (crates/cli)<br/>check / pay / approve / reject / eval"]
        UI["Local web UI<br/>doppel serve (127.0.0.1:8787)"]
        Scripts["Deploy and demo scripts<br/>scripts/deploy.sh / scripts/demo.sh"]

        Matcher["Matcher (crates/matcher)<br/>vendor resolution, duplicate and similarity rules, invoice hash"]

        subgraph Files["Local state files (gitignored)"]
            direction TB
            Vendors["data/vendors.json<br/>vendor ID -> wallet"]
            History["data/history.json<br/>paid invoices"]
            Pending["data/pending.json<br/>held invoices"]
        end

        Env[".env<br/>network, contract ID, identities, cap"]

        CLI --> Matcher
        UI --> Matcher
        Matcher -->|reads| Vendors
        Matcher -->|reads| History
        Matcher -->|reads| Pending
        CLI -->|reads/writes| History
        CLI -->|reads/writes| Pending
        UI -->|reads/writes| History
        UI -->|reads/writes| Pending
        Scripts -->|seeds| Vendors
        Scripts -->|seeds| History
        Scripts -->|seeds| Pending
        Scripts -->|writes| Env
    end

    StellarCLI["Stellar CLI<br/>stellar (operator and approver identities)"]

    subgraph Net["Stellar Testnet"]
        direction TB
        Escrow["Soroban escrow contract<br/>contracts/escrow"]
        Onchain["On-chain storage<br/>vendor registry, invoice status, config"]
        SAC["Native XLM Stellar Asset Contract<br/>escrow balance"]
        Wallet["Vendor wallets"]
    end

    CLI --> StellarCLI
    UI --> StellarCLI
    Scripts -->|build, deploy, fund, register| StellarCLI
    StellarCLI -->|submit / status| Escrow
    StellarCLI -->|approve / reject / set_vendor_wallet| Escrow
    Escrow -->|reads/writes| Onchain
    Escrow -->|transfer from escrow| SAC
    SAC -->|payout| Wallet
```

The matcher and local JSON state run off-chain. Value-moving actions go through the Stellar CLI to the Soroban escrow contract, which enforces operator/approver authorization, the on-chain vendor wallet registry, duplicate-hash protection, and the per-invoice auto-pay cap.

### Invoice lifecycle

```text
invoice JSON
   |
   v
normalize + evaluate vs paid history + pending held invoices  (crates/matcher)
   |
   +--> Clear --> hold=false --> Soroban escrow submit
   |                                |
   |                                +--> under cap: pay registered vendor wallet --> Paid
   |                                +--> over cap:  store Held ------------------+
   |                                                                             |
   +--> Hold  --> hold=true  --> Soroban escrow submit --> store Held -----------+
                                                                                 |
                                                              approver approve / reject
                                                                     |          |
                                                                   Paid     Rejected
```

- **Matcher (`doppel-matcher`)** runs before payment. It resolves the vendor by name against the local registry and checks the invoice against paid history **and** pending held invoices. Any match produces `Hold` with explicit reason codes.
- **CLI (`doppel`)** inspects the verdict and calls the escrow contract. On-chain status is authoritative: history is only appended when the contract reports `Paid` (or when an approver approves a held entry). Rejected invoices are removed from pending state.
- **Local web UI (`doppel serve`)** serves a single page from the Rust binary and reuses the same matcher, local history/pending files, and Stellar CLI calls. The browser never receives secret keys; approve/reject are labeled as testnet actions in the UI.
- **Escrow contract (`doppel-escrow`)** never trusts invoice text or an arbitrary payee address. It stores a 32-byte invoice hash, a vendor ID, and an amount; the payee wallet is always looked up from its on-chain vendor registry. It enforces the auto-pay cap itself, so even a clear verdict above the cap becomes `Held`.

### Invoice format

```json
{
  "vendor": "Acme Analytics Ltd.",
  "number": "INV-0042",
  "amount": "1250000",
  "issued_day": 20780,
  "items": ["Monthly dashboard subscription", "Data export add-on"],
  "wallet": "GBPTEU7HPDO4ZHOKDRXMNNFHZ55PPTVCQZYASCWP7CXFSWPJRH7VIWVK"
}
```

- `amount` is an `i128` number of stroops, serialized as a decimal **string** in JSON.
- `issued_day` is an integer day counter (days since the Unix epoch); only day gaps are compared.
- `wallet` is the vendor payout address proposed by the invoice.
- `items` is a list of line-item descriptions.

Local registry (`data/vendors.json`) maps canonical vendor IDs to registered wallet addresses. Vendor identity comes from the invoice vendor name only; the invoice wallet is checked against the registered wallet but never used to identify the vendor:

```json
{
  "acme analytics": "GBPTEU7HPDO4ZHOKDRXMNNFHZ55PPTVCQZYASCWP7CXFSWPJRH7VIWVK",
  "northwind supply": "GALWVMJJPXW3MBEKPVBIUSX7DUS3O6B4TVV4ICKD72QLREJRZWRI3CGF"
}
```

### Matching rules

Vendor resolution precedence (name only, never wallet):

1. Exact match on normalized vendor name.
2. Best Jaro-Winkler score `>= 0.90` on normalized vendor names.

If no name matches, the invoice is held with `vendor_not_registered`. If the name matches but the invoice wallet differs from that vendor's registered wallet, the invoice is held with `wallet_mismatch`.

Normalization:

- Vendor names: lowercase, split on non-alphanumeric characters, drop empty tokens, strip trailing legal suffixes `ltd`, `limited`, `inc`, `llc`, `plc`, `co`, join with single spaces.
- Invoice numbers: uppercase, remove non-alphanumeric characters, strip leading zeros from each digit run before joining.
- Item names: lowercase, split on non-alphanumeric characters, join with single spaces.
- Item similarity is the maximum of normalized item-set Jaccard and normalized token-set Jaccard; an empty union scores `0.0`. Token similarity catches reworded line items such as "Monthly dashboard subscription" vs "Dashboard subscription monthly".
- Amount tolerance defaults to `100` basis points (1%, capped at 100) and requires the same vendor, item similarity, and date window; amount tolerance alone never holds an invoice.
- The date window defaults to 14 days. It is configurable, for example 35 days for subscription cadence or 45 days for monthly bills, without changing the global default.
- Two invoices are considered the same vendor if normalized names are equal, Jaro-Winkler `>= 0.90`, or both name-resolve to the same registered vendor ID. Wallet addresses are never used to identify vendors.

An invoice is `Hold` if any rule fires:

| Reason code | Rule |
| --- | --- |
| `vendor_not_registered` | Vendor name cannot be resolved to a registered vendor ID (wallet is ignored) |
| `wallet_mismatch` | Resolved vendor's invoice wallet differs from the registered wallet |
| `duplicate_number` | Same vendor and same normalized number as a paid history or pending held invoice |
| `similar_recent_invoice` | Same vendor, amount within tolerance, item similarity `>= 0.60`, and date gap within the configured window (default 14 days) vs paid history or pending held invoice |

Paid history and pending held invoices are scanned together (history first, then pending). `duplicate_number` takes precedence per earlier invoice and suppresses the similar-invoice check for that pair. A `Clear` verdict requires no reasons. Once a held invoice is rejected it is removed from pending and no longer participates in matching; an approved invoice moves into paid history.

Matching policy overrides are available as global CLI flags or environment variables:

```bash
DOPPEL_DATE_WINDOW_DAYS=35 DOPPEL_AMOUNT_TOLERANCE_BPS=100 cargo run --quiet -p doppel-cli -- check invoice.json
```

The equivalent flags are `--date-window-days` and `--amount-tolerance-bps`. The defaults remain 14 days and 100 bps so the synthetic evaluation stays at 44/44; raising the date window applies only to the process or server where it is configured.

### Invoice hash

The contract identifies invoices by `SHA-256` over these fields, in order, with no extra separators beyond the field framing below:

```text
vendor:<byte-length>:<vendor-as-received>\n
number:<byte-length>:<number-as-received>\n
amount:<byte-length>:<amount decimal string>\n
issued_day:<byte-length>:<issued_day decimal string>\n
wallet:<byte-length>:<wallet-as-received>\n
```

The hash is computed over the invoice fields as received (no normalization), so the contract outcome depends on exactly the invoice submitted. Including `wallet` prevents an attacker from occupying the genuine invoice's hash with a fake payout wallet and blocking the real payment. The CLI and matcher share the implementation in `crates/matcher`.

## Evaluation

The repository includes a synthetic labelled set of 44 cases in `testdata/cases.json` covering:

- disguised invoice numbers, misspelled vendors, legal-suffix changes, changed payout wallets
- resubmitted invoices with new dates, exact duplicates
- monthly rent/bills outside the date window, equal-amount genuine invoices, unrelated vendors
- threshold boundary cases, unregistered vendors, and combined signals

Run the evaluation:

```bash
cargo run --quiet -p doppel-cli -- eval
```

Results on the current dataset, rerun after the vendor-resolution and pending-history fixes:

| System | Accuracy | Catches | Misses | True clears | False alarms |
| --- | --- | --- | --- | --- | --- |
| Doppel fuzzy matcher | **44/44** | 28/28 | 0 | 16/16 | 0 |
| Exact-hash baseline | 18/44 | 2/28 | 26 | 16/16 | 0 |

The synthetic set currently contains no pending entries, so the counts are unchanged by pending support. The eval loader also accepts an optional `pending` array and includes pending held invoices in both the Doppel evaluation and exact-hash baseline. The exact-hash baseline only catches identical invoice hashes and misses all disguised variants. These numbers describe a small synthetic set made for this project; they are not a claim about production fraud rates.

## Soroban escrow contract

Source: `contracts/escrow/src/lib.rs`. Built artifact: `target/wasm32v1-none/release/doppel_escrow.wasm` (6363 bytes optimized, Wasm hash `2b6cb8e25ef3cb2205da404d4d7446527bd977b49a4ae5e40cd2f79c4dc48f88`, 6 exported functions).

Interface:

```text
__constructor(operator: Address, approver: Address, token: Address, max_auto_amount: i128)
set_vendor_wallet(vendor_id: String, wallet: Address)       // approver only
submit(invoice_hash: BytesN<32>, vendor_id: String, amount: i128, hold: bool)  // operator only
approve(invoice_hash: BytesN<32>)                          // approver only, Held only
reject(invoice_hash: BytesN<32>)                           // approver only, Held only
status(invoice_hash: BytesN<32>) -> InvoiceStatus
```

- `InvoiceStatus`: `Missing`, `Held`, `Paid`, `Rejected`; unknown hashes return `Missing`.
- Constructor rejects equal operator/approver addresses and non-positive caps.
- `submit` requires a positive amount and rejects an already-known hash. It stores `Held` if `hold == true` or if `amount > max_auto_amount`; otherwise it requires a registered vendor, marks `Paid`, and transfers from the contract's token balance to the registered vendor wallet.
- `approve` and `reject` require `Held`. `approve` re-checks the vendor registry and pays the currently registered wallet.
- Vendor wallets live in persistent `Vendor(vendor_id)` entries; invoices live in persistent `Invoice(hash)` entries. Both get TTL extension (`TTL_THRESHOLD = 17_280`, `TTL_EXTEND_TO = 518_400` ledgers).
- Events: `vend_set` (vendor wallet change), `inv_held`, `inv_paid`, `inv_rej`.
- Errors: `InvalidConfig=1`, `VendorNotRegistered=2`, `DuplicateInvoice=3`, `InvalidAmount=4`, `InvoiceNotFound=5`, `NotHeld=6`, `InvalidVendorId=7`.

The demo token is the Stellar Testnet **native XLM Stellar Asset Contract** (`CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC`). The contract is token-agnostic: any SAC address can be passed to the constructor. The deploy script seeds the contract from the operator's balance with a SAC `transfer`.

### Security model and limitations

- Payees always come from the on-chain vendor registry, never from invoice input. A compromised invoice cannot redirect funds to an attacker wallet on-chain.
- The approver role is separate from the operator role and is required for held and above-cap invoices.
- The contract enforces a **per-invoice** auto-pay cap and rejects duplicate invoice hashes.
- The matcher runs off-chain, so the contract trusts the operator's `hold` flag. A compromised operator could pass `hold=false` for a disguised invoice that the matcher would have held; the per-invoice cap and on-chain payee allowlist remain enforced. This is documented as a deliberate prototype trade-off.
- There is no total spend or time-window budget cap inside the contract yet.
- Invoice contents are not stored on-chain; only the hash, vendor ID, amount, status, and events are recorded. Local history/pending state is file-based for the demo; a production deployment would use a database or indexed event store.
- `doppel serve` is a local-only demo with no user authentication. For convenience, one local user holds both operator and approver roles; approve/reject buttons are explicitly labeled as testnet actions. The server binds to `127.0.0.1` and checks `Host` and `Origin`, but it must not be exposed to untrusted networks.
- Testnet resets and Friendbot rate limits can affect script runs; `scripts/deploy.sh` redeploys a fresh contract when run.

## Contract and CLI usage

Build and test everything:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run --quiet -p doppel-cli -- eval
stellar contract build
```

The Stellar CLI must be on `PATH`. If it is installed at `$HOME/.local/bin`, either add that directory to `PATH` or run the scripts, which do it automatically.

Manual CLI flow after `./scripts/deploy.sh`:

```bash
set -a
source .env
set +a

cargo run --quiet -p doppel-cli -- check data/demo/invoice_clean.json
cargo run --quiet -p doppel-cli -- pay data/demo/invoice_clean.json
cargo run --quiet -p doppel-cli -- reject <held-invoice-hash>
cargo run --quiet -p doppel-cli -- approve <held-invoice-hash>
```

`check` and `pay` evaluate against paid history and `data/pending.json` (held invoices); `reject` removes the entry from pending and `approve` moves it into history. `pay` reads `DOPPEL_CONTRACT_ID`, `STELLAR_NETWORK` (default `testnet`), and `DOPPEL_OPERATOR` (default `doppel-operator`). `approve` and `reject` read `DOPPEL_CONTRACT_ID`, `STELLAR_NETWORK`, and `DOPPEL_APPROVER` (default `doppel-approver`). Local file locations are configurable with `DOPPEL_HISTORY`, `DOPPEL_VENDORS`, and `DOPPEL_PENDING` or the matching `--history`, `--vendors`, `--pending` flags. Matching policy is configurable with `DOPPEL_DATE_WINDOW_DAYS`, `DOPPEL_AMOUNT_TOLERANCE_BPS` (capped at 100 bps), or `--date-window-days` / `--amount-tolerance-bps`. `STELLAR_BIN` can override the `stellar` executable name.

`.env.example` documents the variables generated by the deployment scripts.

### Local web UI (`doppel serve`)

See [Run the local web app from a fresh clone](#run-the-local-web-app-from-a-fresh-clone) for the complete first-time setup, including Stellar CLI `PATH`/`STELLAR_BIN` configuration. If you already deployed, load `.env` and start the local server:

```bash
set -a
source .env
set +a
cargo run --quiet -p doppel-cli -- serve
# open http://127.0.0.1:8787
```

The server uses `DOPPEL_HISTORY`, `DOPPEL_VENDORS`, `DOPPEL_PENDING`, `DOPPEL_CONTRACT_ID`, `STELLAR_NETWORK`, `DOPPEL_OPERATOR`, `DOPPEL_APPROVER`, `DOPPEL_DATE_WINDOW_DAYS`, `DOPPEL_AMOUNT_TOLERANCE_BPS`, and `STELLAR_BIN`. `--port` (or `DOPPEL_SERVE_PORT`, default `8787`) changes the port and `--contract-id` overrides the contract ID. If no contract ID is configured, check and CSV import still work, while pay/approve/reject return a clear error until you deploy, source `.env`, and restart the server. If `stellar` is installed outside the server's `PATH`, set `STELLAR_BIN` in `.env` to its absolute path before starting the server.

From the page:

- The Overview dashboard shows summary metrics (**Held for review**, **Paid today**, **Blocked duplicates**, **Network**), the four-step payment safety flow **Invoice received → Risk checked → Payment decision → Settled**, sample scenario cards, held payments requiring action, and recent paid history. Tabs switch between **Overview**, **Check & pay**, **Held**, **History**, and **Vendors**; the visible warning **Testnet only · local demo · keys never enter the browser.** and `Local` / `Testnet` badges remain in the header.
- Use **Try scenario** on the clean, disguised-duplicate, or above-cap card to prepare sample data if needed, fill the invoice, and run the check. **Load sample data** seeds the same paid history and pending holds without editing JSON.
- Fill in the invoice form on **Check & pay** or upload one invoice JSON object, check the verdict, then submit to escrow. Clear invoices pay automatically; matcher holds and above-cap invoices become pending. Successful actions show `Paid`, `Held`, or `Rejected` badges with transaction links, and the safety flow updates to the current decision or settlement step.
- A held invoice shows a **Why was this held?** panel with each raw reason code and plain-language explanation, plus a side-by-side comparison against the matching paid or pending invoice with differing fields highlighted.
- Held approval cases on **Overview** and **Held** show the vendor, amount, **Held because:** bullets, related invoice, recommended action, and **Reject payment** / **Approve payment** buttons. These are Stellar Testnet actions with confirmation; approval moves the invoice to paid history and rejection removes it from pending.
- Import paid history from CSV. Required columns: `vendor, number, amount, issued_day, wallet`; optional `items` may be semicolon/pipe-separated or a JSON array. Quoted fields are supported, and duplicate invoice hashes are skipped.

The server binds only to `127.0.0.1`, validates `Host` on every request, and requires a matching local `Origin` plus `Content-Type: application/json` for POST requests. Responses include a restrictive Content-Security-Policy and `nosniff` headers. This is a local demo tool with **no user authentication**: one local user deliberately holds both operator and approver roles as a shortcut, and approve/reject are labeled as Stellar Testnet actions in the confirmation and section copy. Signing happens in the server-side Stellar CLI, so secret keys never enter the browser. Do not expose `doppel serve` to untrusted networks.

## Repository layout

```text
Cargo.toml                  Rust workspace
crates/
  matcher/                  normalization, matching rules, invoice hash, matcher tests
  cli/                      doppel CLI: check, pay, approve, reject, eval, serve
    src/serve.html          local web UI served by doppel serve
contracts/
  escrow/                   Soroban escrow contract and contract tests
testdata/
  cases.json                synthetic evaluation set, history, vendor registry
scripts/
  check-prerequisites.sh    verify Rust, wasm target, Stellar CLI, testnet access
  deploy.sh                 build, deploy, seed, register vendors, write .env
  demo.sh                   one-command end-to-end testnet demo with final summary
.env.example                documented environment variables
```

## Testnet deployment

Last verified on **2026-12-29** on Stellar Testnet using Stellar CLI 30.1.0, after the wallet-bound invoice hash and matcher policy updates.

- Contract: [`CDGU5BBB6F5KGTH6ZBQZFAZONEE3I5A4YODSS2IX3C3DCRFHVEMHCTS3`](https://stellar.expert/explorer/testnet/contract/CDGU5BBB6F5KGTH6ZBQZFAZONEE3I5A4YODSS2IX3C3DCRFHVEMHCTS3)
- Native XLM SAC: `CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC`
- Operator: `GD2DTQEDUSTJ2FWE2MH5UBZK3YIVMA7CYWTVKBQXOFYKUNAW3OGRR5HS`
- Approver: `GDLPR3K4GKBUNBGJRLH6RLLBZ5POZRPPVOYNEFCB6LX4B3UEKGXRPGDO`
- Wasm hash: `2b6cb8e25ef3cb2205da404d4d7446527bd977b49a4ae5e40cd2f79c4dc48f88`

| Action | Transaction |
| --- | --- |
| Deploy escrow contract | [`d2e0231e9b70224be220b983a62180157721cf999fe5155829ce7b5a6a3fe32a`](https://stellar.expert/explorer/testnet/tx/d2e0231e9b70224be220b983a62180157721cf999fe5155829ce7b5a6a3fe32a) |
| Seed contract with 10 XLM (100,000,000 stroops) | [`a76ce0c1e6db4da97c535461e164baa7dafc638cfd9a99afb60e29d22e3226b1`](https://stellar.expert/explorer/testnet/tx/a76ce0c1e6db4da97c535461e164baa7dafc638cfd9a99afb60e29d22e3226b1) |
| Register `acme analytics` wallet | [`25147f79559b7d2db9f6b3030f3464de28b623354756338860293b73cac780f7`](https://stellar.expert/explorer/testnet/tx/25147f79559b7d2db9f6b3030f3464de28b623354756338860293b73cac780f7) |
| Register `northwind supply` wallet | [`ab4484517bb2ca2e32d0ac2a48bf6843d4f8309f5e9af046353e6215e64235c4`](https://stellar.expert/explorer/testnet/tx/ab4484517bb2ca2e32d0ac2a48bf6843d4f8309f5e9af046353e6215e64235c4) |
| Demo: clean Acme invoice paid | [`367e417f7479737d0feb0f6cbef41a465511239c293deef061a6a521be105774`](https://stellar.expert/explorer/testnet/tx/367e417f7479737d0feb0f6cbef41a465511239c293deef061a6a521be105774) |
| Demo: disguised duplicate held | [`139c60ab0880fb7a0072787908cd1bbabc611e2805db7bfb0e6959886740dd48`](https://stellar.expert/explorer/testnet/tx/139c60ab0880fb7a0072787908cd1bbabc611e2805db7bfb0e6959886740dd48) |
| Demo: held duplicate rejected | [`ce67cdfeb6de8c1b50e421128470d18e43b1a9a584d2afff859de06774b33aed`](https://stellar.expert/explorer/testnet/tx/ce67cdfeb6de8c1b50e421128470d18e43b1a9a584d2afff859de06774b33aed) |
| Demo: genuine Northwind invoice paid | [`7f3a2485561a27a6ce7519909dc45c7d2c53302af2538d87d06d0cf753f9efe6`](https://stellar.expert/explorer/testnet/tx/7f3a2485561a27a6ce7519909dc45c7d2c53302af2538d87d06d0cf753f9efe6) |
| Demo: above-cap invoice held | [`1a76edf52ec24e82faea1551107b32002af09416382a93153e66d985704fe169`](https://stellar.expert/explorer/testnet/tx/1a76edf52ec24e82faea1551107b32002af09416382a93153e66d985704fe169) |
| Demo: above-cap invoice approved and paid | [`b2427851003cd7b6e8ad8c4ba65f62c95fa5a96e6d8ad579e5342a404a7ea8eb`](https://stellar.expert/explorer/testnet/tx/b2427851003cd7b6e8ad8c4ba65f62c95fa5a96e6d8ad579e5342a404a7ea8eb) |

### Verification path

The contract and transaction links in the table above are the pinned testnet verification path for this submission. Use them in order: open the contract link, then confirm each setup transaction (deploy, seed, vendor registration) and each demo outcome (clean payment, held duplicate, rejected duplicate, genuine payment, above-cap hold, approved payment) on Stellar Expert. Each action corresponds to the local state and balance changes described in the `scripts/demo.sh` final summary.

These links are also recorded locally in `data/deploy.log` (deployment setup) and printed by `scripts/demo.sh` (demo actions). Re-running the scripts deploys a fresh contract and produces new IDs and links; do not replace the pinned table above unless intentionally publishing a new verification run.
