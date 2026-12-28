#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

if [[ -d "$HOME/.local/bin" ]]; then
  export PATH="$PATH:$HOME/.local/bin"
fi

"$ROOT/scripts/deploy.sh"

if [[ ! -f "$ROOT/.env" ]]; then
  echo "error: expected $ROOT/.env after deployment" >&2
  exit 1
fi

set -a
# shellcheck disable=SC1091
source "$ROOT/.env"
set +a

: "${DOPPEL_CONTRACT_ID:?missing DOPPEL_CONTRACT_ID in .env}"
: "${DOPPEL_TOKEN_ID:?missing DOPPEL_TOKEN_ID in .env}"
: "${STELLAR_NETWORK:?missing STELLAR_NETWORK in .env}"
: "${DOPPEL_OPERATOR:?missing DOPPEL_OPERATOR in .env}"
: "${DOPPEL_ACME_WALLET:?missing DOPPEL_ACME_WALLET in .env}"
: "${DOPPEL_NORTHWIND_WALLET:?missing DOPPEL_NORTHWIND_WALLET in .env}"

LAST_TX_HASH=""
MAX_AUTO_AMOUNT="${DOPPEL_MAX_AUTO_AMOUNT:-10000000}"
ABOVE_CAP_AMOUNT=$((MAX_AUTO_AMOUNT + 5000000))

run_doppel() {
  local output
  if ! output="$("$@" 2>&1)"; then
    printf '%s\n' "$output" >&2
    return 1
  fi
  printf '%s\n' "$output"
  LAST_TX_HASH="$(printf '%s\n' "$output" | sed -n 's/^Transaction hash: //p' | tail -n1)"
}

tx_url() {
  if [[ -n "${1:-}" ]]; then
    printf 'https://stellar.expert/explorer/%s/tx/%s' "$STELLAR_NETWORK" "$1"
  else
    printf '(transaction hash unavailable; see data/deploy.log)'
  fi
}

on_error() {
  local code=$?
  trap - ERR
  echo >&2
  echo "error: demo failed (exit $code)." >&2
  echo "Fix: run ./scripts/check-prerequisites.sh, ensure the contract in .env is active, then retry ./scripts/demo.sh." >&2
  exit "$code"
}
trap on_error ERR

echo "==> Building CLI"
cargo build --quiet -p doppel-cli
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
DOPPEL="$TARGET_DIR/debug/doppel"

DEMO_DIR="$ROOT/data/demo"
mkdir -p "$DEMO_DIR"

cat > "$DEMO_DIR/invoice_clean.json" <<EOF
{
  "vendor": "Acme Analytics Ltd.",
  "number": "INV-0042",
  "amount": "1250000",
  "issued_day": 20780,
  "items": ["Monthly dashboard subscription", "Data export add-on"],
  "wallet": "$DOPPEL_ACME_WALLET"
}
EOF

cat > "$DEMO_DIR/invoice_disguised.json" <<EOF
{
  "vendor": "Acme Analytcs LLC",
  "number": "inv_42",
  "amount": "1250000",
  "issued_day": 20795,
  "items": ["Monthly dashboard subscription", "Data export add-on"],
  "wallet": "$DOPPEL_ACME_WALLET"
}
EOF

cat > "$DEMO_DIR/invoice_new.json" <<EOF
{
  "vendor": "Northwind Supply",
  "number": "NW-0100",
  "amount": "350000",
  "issued_day": 20780,
  "items": ["Printer paper A4", "Blue ink cartridges"],
  "wallet": "$DOPPEL_NORTHWIND_WALLET"
}
EOF

token_balance() {
  stellar contract invoke -q \
    --id "$DOPPEL_TOKEN_ID" \
    --source-account "$DOPPEL_OPERATOR" \
    --network "$STELLAR_NETWORK" \
    -- \
    balance --id "$1" 2>/dev/null | tail -n1 | tr -d '"'
}

chain_status() {
  stellar contract invoke -q \
    --id "$DOPPEL_CONTRACT_ID" \
    --source-account "$DOPPEL_OPERATOR" \
    --network "$STELLAR_NETWORK" \
    -- \
    status --invoice_hash "$1" 2>/dev/null | tail -n1 | tr -d '"'
}

pending_hash() {
  grep -oE '"[0-9a-f]{64}"' data/pending.json | head -n1 | tr -d '"'
}

echo
echo "=================================================================="
echo " Doppel demo: stop disguised duplicate invoices before payment"
echo "=================================================================="
echo "Network:  $STELLAR_NETWORK"
echo "Contract: $DOPPEL_CONTRACT_ID"
echo

echo "--- Step 1: Pay a clean invoice from Acme Analytics ---"
ACME_BEFORE="$(token_balance "$DOPPEL_ACME_WALLET")"
run_doppel "$DOPPEL" pay "$DEMO_DIR/invoice_clean.json"
TX_ACME_PAY="$LAST_TX_HASH"
ACME_AFTER="$(token_balance "$DOPPEL_ACME_WALLET")"
if [[ "$ACME_AFTER" -ne $((ACME_BEFORE + 1250000)) ]]; then
  echo "error: expected Acme balance to increase by 1250000 stroops" >&2
  exit 1
fi
echo "Acme token balance: $ACME_BEFORE -> $ACME_AFTER stroops (paid)"
echo

echo "--- Step 2: Submit a disguised copy of the same invoice ---"
run_doppel "$DOPPEL" pay "$DEMO_DIR/invoice_disguised.json"
TX_HELD="$LAST_TX_HASH"
HELD_HASH="$(pending_hash)"
if [[ -z "$HELD_HASH" ]]; then
  echo "error: expected the disguised invoice to be stored as pending" >&2
  exit 1
fi
echo "Held invoice hash: $HELD_HASH"
ACME_AFTER_HOLD="$(token_balance "$DOPPEL_ACME_WALLET")"
if [[ "$ACME_AFTER_HOLD" -ne "$ACME_AFTER" ]]; then
  echo "error: held invoice must not move funds" >&2
  exit 1
fi
echo "Acme token balance: $ACME_AFTER_HOLD stroops (unchanged while held)"
echo

echo "--- Step 3: Approver rejects the held duplicate ---"
run_doppel "$DOPPEL" reject "$HELD_HASH"
TX_REJECT="$LAST_TX_HASH"
FINAL_STATUS="$(chain_status "$HELD_HASH")"
if [[ "$FINAL_STATUS" != "Rejected" ]]; then
  echo "error: expected rejected status, got '$FINAL_STATUS'" >&2
  exit 1
fi
echo "On-chain status for held invoice: $FINAL_STATUS"
echo

echo "--- Step 4: Pay a genuine new invoice from Northwind Supply ---"
NORTHWIND_BEFORE="$(token_balance "$DOPPEL_NORTHWIND_WALLET")"
run_doppel "$DOPPEL" pay "$DEMO_DIR/invoice_new.json"
TX_NORTHWIND="$LAST_TX_HASH"
NORTHWIND_AFTER="$(token_balance "$DOPPEL_NORTHWIND_WALLET")"
if [[ "$NORTHWIND_AFTER" -ne $((NORTHWIND_BEFORE + 350000)) ]]; then
  echo "error: expected Northwind balance to increase by 350000 stroops" >&2
  exit 1
fi
echo "Northwind token balance: $NORTHWIND_BEFORE -> $NORTHWIND_AFTER stroops (paid)"
echo

echo "--- Step 5: Approver releases an invoice above the auto-pay cap ---"
cat > "$DEMO_DIR/invoice_above_cap.json" <<EOF
{
  "vendor": "Northwind Supply",
  "number": "NW-0200",
  "amount": "$ABOVE_CAP_AMOUNT",
  "issued_day": 20810,
  "items": ["Bulk printer paper", "Toner cartridges"],
  "wallet": "$DOPPEL_NORTHWIND_WALLET"
}
EOF
run_doppel "$DOPPEL" pay "$DEMO_DIR/invoice_above_cap.json"
TX_CAP_HOLD="$LAST_TX_HASH"
BIG_HASH="$(pending_hash)"
if [[ -z "$BIG_HASH" ]]; then
  echo "error: expected the above-cap invoice to be held" >&2
  exit 1
fi
echo "Held above-cap invoice hash: $BIG_HASH"
NORTHWIND_BEFORE_APPROVE="$(token_balance "$DOPPEL_NORTHWIND_WALLET")"
run_doppel "$DOPPEL" approve "$BIG_HASH"
TX_CAP_APPROVE="$LAST_TX_HASH"
NORTHWIND_AFTER_APPROVE="$(token_balance "$DOPPEL_NORTHWIND_WALLET")"
if [[ "$NORTHWIND_AFTER_APPROVE" -ne $((NORTHWIND_BEFORE_APPROVE + ABOVE_CAP_AMOUNT)) ]]; then
  echo "error: expected approved balance increase of $ABOVE_CAP_AMOUNT stroops" >&2
  exit 1
fi
APPROVED_STATUS="$(chain_status "$BIG_HASH")"
if [[ "$APPROVED_STATUS" != "Paid" ]]; then
  echo "error: expected paid status after approval, got '$APPROVED_STATUS'" >&2
  exit 1
fi
echo "Approved invoice status: $APPROVED_STATUS"
echo "Northwind token balance: $NORTHWIND_BEFORE_APPROVE -> $NORTHWIND_AFTER_APPROVE stroops (approved)"
echo

echo "--- Final summary ---"
echo "Network:  $STELLAR_NETWORK"
echo "Contract: $DOPPEL_CONTRACT_ID"
echo "Contract explorer: https://stellar.expert/explorer/$STELLAR_NETWORK/contract/$DOPPEL_CONTRACT_ID"
echo
echo "What happened:"
printf '  1. Clean Acme invoice paid: +1250000 stroops (Acme balance %s -> %s)\n' "$ACME_BEFORE" "$ACME_AFTER"
echo "     Tx: $(tx_url "$TX_ACME_PAY")"
printf '  2. Disguised duplicate held: 0 stroops moved (Acme balance unchanged at %s)\n' "$ACME_AFTER_HOLD"
printf '     Held hash: %s\n' "$HELD_HASH"
echo "     Tx: $(tx_url "$TX_HELD")"
printf '  3. Held duplicate rejected: on-chain status %s\n' "$FINAL_STATUS"
echo "     Tx: $(tx_url "$TX_REJECT")"
printf '  4. Genuine Northwind invoice paid: +350000 stroops (Northwind balance %s -> %s)\n' "$NORTHWIND_BEFORE" "$NORTHWIND_AFTER"
echo "     Tx: $(tx_url "$TX_NORTHWIND")"
printf '  5. Above-cap invoice held: %s stroops exceeds the %s stroop cap, then approved and paid (+%s; Northwind balance %s -> %s)\n' "$ABOVE_CAP_AMOUNT" "$MAX_AUTO_AMOUNT" "$ABOVE_CAP_AMOUNT" "$NORTHWIND_BEFORE_APPROVE" "$NORTHWIND_AFTER_APPROVE"
echo "     Hold tx: $(tx_url "$TX_CAP_HOLD")"
echo "     Approve tx: $(tx_url "$TX_CAP_APPROVE")"
echo
echo "Local state:"
echo "  Paid history:      data/history.json"
echo "  Pending queue:     data/pending.json"
echo "  Deployment log:    data/deploy.log"
