# Doppel

**Catch disguised duplicate invoices before a Stellar payment leaves.**

Doppel is a Stellar testnet prototype: an off-chain fuzzy invoice matcher paired with a Soroban escrow contract. It flags near-duplicate invoices (changed invoice numbers, misspelled vendor names, tweaked legal suffixes, wrong payout wallets, or recent look-alike charges) and holds them for a separate approver instead of paying automatically.

Built from scratch for **Stellar Hacks: Full Orbit**.

- Repository: <https://github.com/Timosdev99/doppel-stellar>
- Evaluation data is **synthetic**, created for this project. No customer or real invoice data is included.
- License: MIT

## What works today

- Workspace with three Rust crates: `crates/matcher`, `crates/cli`, and `contracts/escrow`.
- Deterministic matcher with normalization, Jaro-Winkler vendor matching, item Jaccard similarity, date-window and duplicate-number rules, plus stable invoice hashing.
- CLI with `check`, `pay`, `approve`, `reject`, and `eval` commands.
- Soroban escrow contract with operator/approver roles, on-chain vendor wallet registry, per-invoice auto-pay cap, held/rejected/paid states, events, TTL extension, and duplicate-hash protection.
- One-command testnet demo: `./scripts/demo.sh` builds, deploys a fresh escrow contract, funds it, registers vendors, and runs both the reject and approve paths with on-chain balance assertions.
- Unit tests for the matcher and contract, plus an end-to-end testnet run. See [Testnet deployment](#testnet-deployment).

## Quick start: one-command demo

Prerequisites:

- A recent stable Rust toolchain and `cargo`
- `wasm32v1-none` target: `rustup target add wasm32v1-none`
- Stellar CLI 30.x on `PATH` (tested with 30.1.0). The scripts also look in `$HOME/.local/bin`.
- Internet access to Stellar Testnet and Friendbot

```bash
git clone https://github.com/Timosdev99/doppel-stellar.git
cd doppel-stellar
./scripts/demo.sh
```

`scripts/demo.sh` redeploys a fresh testnet contract on every run, so repeated runs are isolated. It prints the deployment summary and then demonstrates:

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

## How Doppel works

```text
invoice JSON
   |
   v
normalize + evaluate against paid history   (crates/matcher)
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

- **Matcher (`doppel-matcher`)** runs before payment. It resolves the vendor against the local registry and checks the invoice against paid history. Any match produces `Hold` with explicit reason codes.
- **CLI (`doppel`)** inspects the verdict and calls the escrow contract. On-chain status is authoritative: history is only appended when the contract reports `Paid` (or when an approver approves a held entry).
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

Local registry (`data/vendors.json`) maps canonical vendor IDs to registered wallet addresses:

```json
{
  "acme analytics": "GBPTEU7HPDO4ZHOKDRXMNNFHZ55PPTVCQZYASCWP7CXFSWPJRH7VIWVK",
  "northwind supply": "GALWVMJJPXW3MBEKPVBIUSX7DUS3O6B4TVV4ICKD72QLREJRZWRI3CGF"
}
```

### Matching rules

Vendor resolution precedence:

1. Exact match on normalized vendor name.
2. Invoice wallet matches a registered vendor wallet.
3. Best Jaro-Winkler score `>= 0.90` on normalized vendor names.

Normalization:

- Vendor names: lowercase, split on non-alphanumeric characters, drop empty tokens, strip trailing legal suffixes `ltd`, `limited`, `inc`, `llc`, `plc`, `co`, join with single spaces.
- Invoice numbers: uppercase, remove non-alphanumeric characters, strip leading zeros from each digit run before joining.
- Item names: lowercase, split on non-alphanumeric characters, join with single spaces.
- Item similarity is the Jaccard similarity of the normalized item sets; an empty union scores `0.0`.
- Two invoices are considered the same vendor if normalized names are equal, Jaro-Winkler `>= 0.90`, they share the same registered wallet, or both resolve to the same registered wallet.

An invoice is `Hold` if any rule fires:

| Reason code | Rule |
| --- | --- |
| `vendor_not_registered` | Vendor cannot be resolved to a registered vendor ID |
| `wallet_mismatch` | Resolved vendor's invoice wallet differs from the registered wallet |
| `duplicate_number` | Same vendor and same normalized number as a paid history invoice |
| `similar_recent_invoice` | Same vendor, equal amount, item Jaccard `>= 0.60`, and `abs(issued_day difference) <= 14` |

`duplicate_number` takes precedence per earlier invoice and suppresses the similar-invoice check for that pair. A `Clear` verdict requires no reasons.

### Invoice hash

The contract identifies invoices by `SHA-256` over these fields, in order, with no extra separators beyond the field framing below:

```text
vendor:<byte-length>:<vendor-as-received>\n
number:<byte-length>:<number-as-received>\n
amount:<byte-length>:<amount decimal string>\n
issued_day:<byte-length>:<issued_day decimal string>\n
```

The hash is computed over the invoice fields as received (no normalization), so the contract outcome depends on exactly the invoice submitted. The CLI and matcher share the implementation in `crates/matcher`.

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

Results on the current dataset:

| System | Accuracy | Catches | Misses | True clears | False alarms |
| --- | --- | --- | --- | --- | --- |
| Doppel fuzzy matcher | **44/44** | 28/28 | 0 | 16/16 | 0 |
| Exact-hash baseline | 18/44 | 2/28 | 26 | 16/16 | 0 |

The exact-hash baseline only catches identical invoice hashes and misses all disguised variants. These numbers describe a small synthetic set made for this project; they are not a claim about production fraud rates.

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

`pay` reads `DOPPEL_CONTRACT_ID`, `STELLAR_NETWORK` (default `testnet`), and `DOPPEL_OPERATOR` (default `doppel-operator`). `approve` and `reject` read `DOPPEL_CONTRACT_ID`, `STELLAR_NETWORK`, and `DOPPEL_APPROVER` (default `doppel-approver`). Local file locations are configurable with `DOPPEL_HISTORY`, `DOPPEL_VENDORS`, and `DOPPEL_PENDING` or the matching `--history`, `--vendors`, `--pending` flags. `STELLAR_BIN` can override the `stellar` executable name.

`.env.example` documents the variables generated by the deployment scripts.

## Repository layout

```text
Cargo.toml                  Rust workspace
crates/
  matcher/                  normalization, matching rules, invoice hash, matcher tests
  cli/                      doppel CLI: check, pay, approve, reject, eval
contracts/
  escrow/                   Soroban escrow contract and contract tests
testdata/
  cases.json                synthetic evaluation set, history, vendor registry
scripts/
  deploy.sh                 build, deploy, seed, register vendors, write .env
  demo.sh                   one-command end-to-end testnet demo
.env.example                documented environment variables
```

## Testnet deployment

Last verified on **2026-12-26** on Stellar Testnet using Stellar CLI 30.1.0.

- Contract: [`CBPEKQPKW76HFXP65FTH3MN2PBSVCZ6BDJTUKU45AD4XYHGECZDJEI6E`](https://stellar.expert/explorer/testnet/contract/CBPEKQPKW76HFXP65FTH3MN2PBSVCZ6BDJTUKU45AD4XYHGECZDJEI6E)
- Native XLM SAC: `CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC`
- Operator: `GD2DTQEDUSTJ2FWE2MH5UBZK3YIVMA7CYWTVKBQXOFYKUNAW3OGRR5HS`
- Approver: `GDLPR3K4GKBUNBGJRLH6RLLBZ5POZRPPVOYNEFCB6LX4B3UEKGXRPGDO`
- Wasm hash: `2b6cb8e25ef3cb2205da404d4d7446527bd977b49a4ae5e40cd2f79c4dc48f88`

| Action | Transaction |
| --- | --- |
| Deploy escrow contract | [`f2431b684edd392460f06cf4fd70602d49d3cd10fa39eaa48e2c1ae39da8479b`](https://stellar.expert/explorer/testnet/tx/f2431b684edd392460f06cf4fd70602d49d3cd10fa39eaa48e2c1ae39da8479b) |
| Seed contract with 10 XLM (100,000,000 stroops) | [`da5f736d91fd4dd13a35f6f561802a757d3e668b5fc79ef6fa7bb63777ef53cc`](https://stellar.expert/explorer/testnet/tx/da5f736d91fd4dd13a35f6f561802a757d3e668b5fc79ef6fa7bb63777ef53cc) |
| Register `acme analytics` wallet | [`8582455005bae2a0444adaa1191deea455f5d54b9987d8da9b9af6681b32a160`](https://stellar.expert/explorer/testnet/tx/8582455005bae2a0444adaa1191deea455f5d54b9987d8da9b9af6681b32a160) |
| Register `northwind supply` wallet | [`51b905733b5a7fc1d9cfbc351dab7bc921cfa5dd2765a5f2098948e88f63ff97`](https://stellar.expert/explorer/testnet/tx/51b905733b5a7fc1d9cfbc351dab7bc921cfa5dd2765a5f2098948e88f63ff97) |
| Demo: clean Acme invoice paid | [`c7447835fd20c0280141d03dff8dddf621d38f300d564d7c3cb655b3f20f2a36`](https://stellar.expert/explorer/testnet/tx/c7447835fd20c0280141d03dff8dddf621d38f300d564d7c3cb655b3f20f2a36) |
| Demo: disguised duplicate held | [`ceeb7c35a286c2ed39127665c618e2131fa48d1ec5309bbac08ab3168be29b18`](https://stellar.expert/explorer/testnet/tx/ceeb7c35a286c2ed39127665c618e2131fa48d1ec5309bbac08ab3168be29b18) |
| Demo: held duplicate rejected | [`c6b6bfccfab9ae14ce3a1f704c508dd6bc00cd7ed35587f9dbaf0d9c84ad54c6`](https://stellar.expert/explorer/testnet/tx/c6b6bfccfab9ae14ce3a1f704c508dd6bc00cd7ed35587f9dbaf0d9c84ad54c6) |
| Demo: genuine Northwind invoice paid | [`b743a62547b5e72d6020d4213d3fe541432c6590b49cb3abffd4734207069a30`](https://stellar.expert/explorer/testnet/tx/b743a62547b5e72d6020d4213d3fe541432c6590b49cb3abffd4734207069a30) |
| Demo: above-cap invoice held | [`ec0c76e1f55a81ff550919017dede3f83375a5e1792d428bb21f03f82391fe12`](https://stellar.expert/explorer/testnet/tx/ec0c76e1f55a81ff550919017dede3f83375a5e1792d428bb21f03f82391fe12) |
| Demo: above-cap invoice approved and paid | [`644501ccdcd7a2f87af99addbf260a58efce1efc5da837bf0baa79e3220c30df`](https://stellar.expert/explorer/testnet/tx/644501ccdcd7a2f87af99addbf260a58efce1efc5da837bf0baa79e3220c30df) |

These transaction links are also recorded locally in `data/deploy.log` (deployment setup) and printed by `scripts/demo.sh` (demo actions). Re-running the scripts deploys a fresh contract and produces new IDs and links.
