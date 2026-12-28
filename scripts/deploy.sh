#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

if [[ -d "$HOME/.local/bin" ]]; then
  export PATH="$PATH:$HOME/.local/bin"
fi

if [[ "${DOPPEL_SKIP_PREREQ_CHECK:-0}" != "1" ]]; then
  "$ROOT/scripts/check-prerequisites.sh"
fi

on_error() {
  local code=$?
  trap - ERR
  echo >&2
  echo "error: deployment failed (exit $code)." >&2
  echo "Fix: run ./scripts/check-prerequisites.sh, check data/deploy.log, then retry ./scripts/deploy.sh." >&2
  exit "$code"
}
trap on_error ERR

if ! command -v stellar >/dev/null 2>&1; then
  echo "error: Stellar CLI ('stellar') is required to deploy the escrow contract." >&2
  exit 1
fi
if ! command -v cargo >/dev/null 2>&1; then
  echo "error: cargo is required to build the escrow contract." >&2
  exit 1
fi

NETWORK="${STELLAR_NETWORK:-testnet}"
OPERATOR="${DOPPEL_OPERATOR:-doppel-operator}"
APPROVER="${DOPPEL_APPROVER:-doppel-approver}"
ACME_ACCOUNT="${DOPPEL_ACME_ACCOUNT:-doppel-acme}"
NORTHWIND_ACCOUNT="${DOPPEL_NORTHWIND_ACCOUNT:-doppel-northwind}"
CONTRACT_ALIAS="${DOPPEL_CONTRACT_ALIAS:-doppel-escrow}"
MAX_AUTO_AMOUNT="${DOPPEL_MAX_AUTO_AMOUNT:-10000000}"
SEED_AMOUNT="${DOPPEL_SEED_AMOUNT:-100000000}"
TARGET_DIR="${CARGO_TARGET_DIR:-target}"
WASM="$TARGET_DIR/wasm32v1-none/release/doppel_escrow.wasm"
LOG="data/deploy.log"

mkdir -p data
: > "$LOG"

ensure_identity() {
  local name="$1"
  if ! stellar keys address "$name" >/dev/null 2>&1; then
    echo "Generating and funding testnet identity: $name" >&2
    stellar keys generate "$name" --network "$NETWORK" --fund >&2
  fi
  stellar keys address "$name" 2>/dev/null
}

echo "==> Preparing Stellar identities on $NETWORK"
OP_ADDR="$(ensure_identity "$OPERATOR")"
AP_ADDR="$(ensure_identity "$APPROVER")"
ACME_ADDR="$(ensure_identity "$ACME_ACCOUNT")"
NORTHWIND_ADDR="$(ensure_identity "$NORTHWIND_ACCOUNT")"

echo "==> Building escrow contract"
stellar contract build 2>&1 | tee -a "$LOG"

if [[ ! -f "$WASM" ]]; then
  echo "error: expected contract artifact not found at $WASM" >&2
  exit 1
fi

TOKEN_ID="$(stellar contract id asset --asset native --network "$NETWORK" 2>/dev/null | tail -n1)"
if [[ ! "$TOKEN_ID" =~ ^C[A-Z0-9]{55}$ ]]; then
  echo "error: could not resolve the native XLM Stellar Asset Contract on $NETWORK" >&2
  exit 1
fi

echo "==> Deploying escrow contract"
stellar contract deploy \
  --wasm "$WASM" \
  --source-account "$OPERATOR" \
  --network "$NETWORK" \
  --alias "$CONTRACT_ALIAS" \
  -- \
  --operator "$OP_ADDR" \
  --approver "$AP_ADDR" \
  --token "$TOKEN_ID" \
  --max_auto_amount "$MAX_AUTO_AMOUNT" 2>&1 | tee -a "$LOG"

CONTRACT_ID="$(stellar contract alias show "$CONTRACT_ALIAS" 2>/dev/null | tail -n1)"
if [[ ! "$CONTRACT_ID" =~ ^C[A-Z0-9]{55}$ ]]; then
  echo "error: could not resolve deployed contract id for alias $CONTRACT_ALIAS" >&2
  exit 1
fi

echo "==> Seeding escrow contract with $SEED_AMOUNT stroops of native XLM"
stellar contract invoke \
  --id "$TOKEN_ID" \
  --source-account "$OPERATOR" \
  --network "$NETWORK" \
  -- \
  transfer \
  --from "$OP_ADDR" \
  --to "$CONTRACT_ID" \
  --amount "$SEED_AMOUNT" 2>&1 | tee -a "$LOG"

register_vendor() {
  local vendor_id="$1"
  local wallet="$2"
  echo "==> Registering vendor '$vendor_id' -> $wallet"
  stellar contract invoke \
    --id "$CONTRACT_ID" \
    --source-account "$APPROVER" \
    --network "$NETWORK" \
    -- \
    set_vendor_wallet \
    --vendor_id "$vendor_id" \
    --wallet "$wallet" 2>&1 | tee -a "$LOG"
}

register_vendor "acme analytics" "$ACME_ADDR"
register_vendor "northwind supply" "$NORTHWIND_ADDR"

cat > data/vendors.json <<EOF
{
  "acme analytics": "$ACME_ADDR",
  "northwind supply": "$NORTHWIND_ADDR"
}
EOF

printf '[]\n' > data/history.json
printf '{}\n' > data/pending.json

cat > .env <<EOF
STELLAR_NETWORK=$NETWORK
DOPPEL_CONTRACT_ID=$CONTRACT_ID
DOPPEL_TOKEN_ID=$TOKEN_ID
DOPPEL_OPERATOR=$OPERATOR
DOPPEL_APPROVER=$APPROVER
DOPPEL_ACME_ACCOUNT=$ACME_ACCOUNT
DOPPEL_NORTHWIND_ACCOUNT=$NORTHWIND_ACCOUNT
DOPPEL_ACME_WALLET=$ACME_ADDR
DOPPEL_NORTHWIND_WALLET=$NORTHWIND_ADDR
DOPPEL_MAX_AUTO_AMOUNT=$MAX_AUTO_AMOUNT
EOF

echo
echo "Deployment complete"
echo "  Network:           $NETWORK"
echo "  Contract ID:       $CONTRACT_ID"
echo "  Token (XLM SAC):   $TOKEN_ID"
echo "  Operator:          $OPERATOR ($OP_ADDR)"
echo "  Approver:          $APPROVER ($AP_ADDR)"
echo "  Acme wallet:       $ACME_ADDR"
echo "  Northwind wallet:  $NORTHWIND_ADDR"
echo "  Max auto amount:   $MAX_AUTO_AMOUNT stroops"
echo "  Deployment log:    $LOG"
echo "  Explorer:          https://stellar.expert/explorer/$NETWORK/contract/$CONTRACT_ID"
