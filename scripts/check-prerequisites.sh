#!/usr/bin/env bash
set -u

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

if [[ -d "$HOME/.local/bin" ]]; then
  export PATH="$PATH:$HOME/.local/bin"
fi

failures=0

check_rust() {
  if command -v cargo >/dev/null 2>&1 && command -v rustc >/dev/null 2>&1; then
    printf 'ok: Rust toolchain (%s; %s)\n' "$(cargo --version)" "$(rustc --version)"
  else
    printf 'missing: Rust toolchain (cargo/rustc not found)\n' >&2
    printf '  Fix: install Rust with rustup from https://rustup.rs, open a new terminal, and rerun this script.\n' >&2
    failures=$((failures + 1))
  fi
}

check_wasm_target() {
  if command -v rustup >/dev/null 2>&1 && rustup target list --installed 2>/dev/null | grep -qx 'wasm32v1-none'; then
    printf 'ok: Rust wasm32v1-none target\n'
  else
    printf 'missing: Rust wasm32v1-none target\n' >&2
    printf '  Fix: install Rust via rustup, then run: rustup target add wasm32v1-none\n' >&2
    failures=$((failures + 1))
  fi
}

check_stellar_cli() {
  if command -v stellar >/dev/null 2>&1; then
    local version
    version="$(stellar --version 2>/dev/null | head -n1 || true)"
    printf 'ok: Stellar CLI (%s)\n' "${version:-version unknown}"
    if [[ -n "$version" && "$version" != stellar\ 3* ]]; then
      printf 'warn: Stellar CLI 30.x is recommended; current version is: %s\n' "$version" >&2
    fi
  else
    printf 'missing: Stellar CLI (stellar not found on PATH or in $HOME/.local/bin)\n' >&2
    printf '  Fix: install Stellar CLI 30.x, add it to PATH (or $HOME/.local/bin), or set STELLAR_BIN=/absolute/path/to/stellar for doppel serve.\n' >&2
    failures=$((failures + 1))
  fi
}

check_network() {
  if ! command -v curl >/dev/null 2>&1; then
    printf 'missing: curl (needed to check Stellar Testnet access)\n' >&2
    printf '  Fix: install curl, or verify manually that horizon-testnet.stellar.org, soroban-testnet.stellar.org, and friendbot.stellar.org are reachable.\n' >&2
    failures=$((failures + 1))
    return
  fi

  if curl -fsS --connect-timeout 5 --max-time 15 https://horizon-testnet.stellar.org/ >/dev/null 2>&1 \
    && curl -sS --connect-timeout 5 --max-time 15 -o /dev/null https://soroban-testnet.stellar.org/ 2>/dev/null \
    && curl -sS --connect-timeout 5 --max-time 15 -o /dev/null https://friendbot.stellar.org/ 2>/dev/null; then
    printf 'ok: Stellar Testnet network access\n'
  else
    printf 'missing: Stellar Testnet network access\n' >&2
    printf '  Fix: check internet connectivity, DNS, VPN/proxy settings, and retry. Deploy/demo need horizon-testnet.stellar.org, soroban-testnet.stellar.org, and friendbot.stellar.org.\n' >&2
    failures=$((failures + 1))
  fi
}

echo "Checking Doppel prerequisites..."
check_rust
check_wasm_target
check_stellar_cli
check_network

if (( failures > 0 )); then
  printf '\nPrerequisite check failed: %d item(s) need attention. Fix the items above, then rerun ./scripts/check-prerequisites.sh.\n' "$failures" >&2
  exit 1
fi

printf '\nAll prerequisites look good. Run ./scripts/demo.sh to deploy and demo, or source .env and start doppel serve.\n'
