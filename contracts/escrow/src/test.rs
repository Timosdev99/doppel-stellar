#![cfg(test)]
extern crate std;

use super::*;
use soroban_sdk::{
    testutils::{storage::Persistent as _, Address as _, Events as _, MockAuth, MockAuthInvoke},
    token::{StellarAssetClient, TokenClient},
    Address, BytesN, Env, IntoVal, String,
};

struct Setup {
    env: Env,
    contract_id: Address,
    operator: Address,
    approver: Address,
    token: Address,
    max_auto_amount: i128,
}

const CONTRACT_BALANCE: i128 = 10_000_000;
const MAX_AUTO: i128 = 1_000_000;

fn setup() -> Setup {
    let env = Env::default();
    env.mock_all_auths();
    let operator = Address::generate(&env);
    let approver = Address::generate(&env);
    let admin = Address::generate(&env);
    let sac = env.register_stellar_asset_contract_v2(admin);
    let token = sac.address();
    let contract_id = env.register(
        Escrow,
        (operator.clone(), approver.clone(), token.clone(), MAX_AUTO),
    );
    StellarAssetClient::new(&env, &token).mint(&contract_id, &CONTRACT_BALANCE);
    Setup {
        env,
        contract_id,
        operator,
        approver,
        token,
        max_auto_amount: MAX_AUTO,
    }
}

fn hash(env: &Env, byte: u8) -> BytesN<32> {
    BytesN::from_array(env, &[byte; 32])
}

fn vendor(env: &Env, name: &str) -> String {
    String::from_str(env, name)
}

fn contract_event_count(s: &Setup) -> usize {
    s.env
        .events()
        .all()
        .filter_by_contract(&s.contract_id)
        .events()
        .len()
}

#[test]
#[should_panic]
fn constructor_rejects_equal_roles() {
    let env = Env::default();
    let operator = Address::generate(&env);
    let token = Address::generate(&env);
    env.register(Escrow, (operator.clone(), operator, token, MAX_AUTO));
}

#[test]
#[should_panic]
fn constructor_rejects_non_positive_cap() {
    let env = Env::default();
    let operator = Address::generate(&env);
    let approver = Address::generate(&env);
    let token = Address::generate(&env);
    env.register(Escrow, (operator, approver, token, 0));
}

#[test]
fn status_is_missing_for_unknown_hash() {
    let s = setup();
    let client = EscrowClient::new(&s.env, &s.contract_id);
    assert_eq!(client.status(&hash(&s.env, 9)), InvoiceStatus::Missing);
}

#[test]
fn set_vendor_wallet_stores_registry_and_emits_event() {
    let s = setup();
    let client = EscrowClient::new(&s.env, &s.contract_id);
    let vendor_id = vendor(&s.env, "acme");
    let wallet = Address::generate(&s.env);

    client.set_vendor_wallet(&vendor_id, &wallet);
    assert_eq!(contract_event_count(&s), 1);
    let auths = s.env.auths();
    assert!(auths.iter().any(|(address, _)| *address == s.approver));
    assert!(!auths.iter().any(|(address, _)| *address == s.operator));

    let key = DataKey::Vendor(vendor_id.clone());
    let stored: Address = s
        .env
        .as_contract(&s.contract_id, || s.env.storage().persistent().get(&key))
        .unwrap();
    assert_eq!(stored, wallet);
    let ttl = s.env.as_contract(&s.contract_id, || {
        s.env.storage().persistent().get_ttl(&key)
    });
    assert!(ttl >= TTL_THRESHOLD);
}

#[test]
fn set_vendor_wallet_rejects_empty_vendor_id() {
    let s = setup();
    let client = EscrowClient::new(&s.env, &s.contract_id);
    let empty = String::from_str(&s.env, "");
    let wallet = Address::generate(&s.env);
    assert_eq!(
        client.try_set_vendor_wallet(&empty, &wallet),
        Err(Ok(Error::InvalidVendorId))
    );
}

#[test]
fn pays_under_cap_to_registered_wallet() {
    let s = setup();
    let client = EscrowClient::new(&s.env, &s.contract_id);
    let token = TokenClient::new(&s.env, &s.token);
    let vendor_id = vendor(&s.env, "acme");
    let wallet = Address::generate(&s.env);
    client.set_vendor_wallet(&vendor_id, &wallet);

    let invoice_hash = hash(&s.env, 1);
    client.submit(&invoice_hash, &vendor_id, &500_000, &false);
    assert_eq!(contract_event_count(&s), 1);

    assert_eq!(client.status(&invoice_hash), InvoiceStatus::Paid);
    assert_eq!(token.balance(&wallet), 500_000);
    assert_eq!(token.balance(&s.contract_id), CONTRACT_BALANCE - 500_000);

    let invoice_key = DataKey::Invoice(invoice_hash.clone());
    let ttl = s.env.as_contract(&s.contract_id, || {
        s.env.storage().persistent().get_ttl(&invoice_key)
    });
    assert!(ttl >= TTL_THRESHOLD);
}

#[test]
fn rejects_duplicate_hash_invalid_amount_and_unknown_vendor() {
    let s = setup();
    let client = EscrowClient::new(&s.env, &s.contract_id);
    let token = TokenClient::new(&s.env, &s.token);
    let vendor_id = vendor(&s.env, "acme");
    let wallet = Address::generate(&s.env);
    let invoice_hash = hash(&s.env, 2);

    assert_eq!(
        client.try_submit(&invoice_hash, &vendor_id, &100, &false),
        Err(Ok(Error::VendorNotRegistered))
    );
    assert_eq!(
        client.try_submit(&invoice_hash, &vendor_id, &0, &false),
        Err(Ok(Error::InvalidAmount))
    );
    assert_eq!(
        client.try_submit(&invoice_hash, &vendor_id, &-5, &false),
        Err(Ok(Error::InvalidAmount))
    );

    client.set_vendor_wallet(&vendor_id, &wallet);
    client.submit(&invoice_hash, &vendor_id, &100_000, &false);
    let balance_after = token.balance(&wallet);
    assert_eq!(
        client.try_submit(&invoice_hash, &vendor_id, &100_000, &false),
        Err(Ok(Error::DuplicateInvoice))
    );
    assert_eq!(
        client.try_submit(&invoice_hash, &vendor_id, &200_000, &true),
        Err(Ok(Error::DuplicateInvoice))
    );
    assert_eq!(token.balance(&wallet), balance_after);
}

#[test]
fn holds_when_flag_true_or_amount_over_cap() {
    let s = setup();
    let client = EscrowClient::new(&s.env, &s.contract_id);
    let token = TokenClient::new(&s.env, &s.token);
    let vendor_id = vendor(&s.env, "acme");
    let wallet = Address::generate(&s.env);
    client.set_vendor_wallet(&vendor_id, &wallet);

    let held_by_flag = hash(&s.env, 3);
    client.submit(&held_by_flag, &vendor_id, &100_000, &true);
    assert_eq!(contract_event_count(&s), 1);
    assert_eq!(client.status(&held_by_flag), InvoiceStatus::Held);
    assert_eq!(token.balance(&wallet), 0);

    let held_by_cap = hash(&s.env, 4);
    client.submit(&held_by_cap, &vendor_id, &(s.max_auto_amount + 1), &false);
    assert_eq!(client.status(&held_by_cap), InvoiceStatus::Held);
    assert_eq!(token.balance(&wallet), 0);
    assert_eq!(token.balance(&s.contract_id), CONTRACT_BALANCE);
}

#[test]
fn approve_pays_held_invoice_once() {
    let s = setup();
    let client = EscrowClient::new(&s.env, &s.contract_id);
    let token = TokenClient::new(&s.env, &s.token);
    let vendor_id = vendor(&s.env, "acme");
    let wallet = Address::generate(&s.env);
    client.set_vendor_wallet(&vendor_id, &wallet);

    let invoice_hash = hash(&s.env, 5);
    client.submit(&invoice_hash, &vendor_id, &750_000, &true);
    assert_eq!(client.status(&invoice_hash), InvoiceStatus::Held);

    client.approve(&invoice_hash);
    assert_eq!(contract_event_count(&s), 1);
    assert_eq!(client.status(&invoice_hash), InvoiceStatus::Paid);
    assert_eq!(token.balance(&wallet), 750_000);

    assert_eq!(client.try_approve(&invoice_hash), Err(Ok(Error::NotHeld)));
    assert_eq!(token.balance(&wallet), 750_000);
}

#[test]
fn reject_marks_held_invoice_rejected_without_paying() {
    let s = setup();
    let client = EscrowClient::new(&s.env, &s.contract_id);
    let token = TokenClient::new(&s.env, &s.token);
    let vendor_id = vendor(&s.env, "acme");
    let wallet = Address::generate(&s.env);
    client.set_vendor_wallet(&vendor_id, &wallet);

    let invoice_hash = hash(&s.env, 6);
    client.submit(&invoice_hash, &vendor_id, &100_000, &true);
    client.reject(&invoice_hash);
    assert_eq!(contract_event_count(&s), 1);

    assert_eq!(client.status(&invoice_hash), InvoiceStatus::Rejected);
    assert_eq!(token.balance(&wallet), 0);
    assert_eq!(client.try_reject(&invoice_hash), Err(Ok(Error::NotHeld)));
    assert_eq!(client.try_approve(&invoice_hash), Err(Ok(Error::NotHeld)));
    assert_eq!(
        client.try_approve(&hash(&s.env, 10)),
        Err(Ok(Error::InvoiceNotFound))
    );
    assert_eq!(
        client.try_reject(&hash(&s.env, 10)),
        Err(Ok(Error::InvoiceNotFound))
    );
}

#[test]
fn held_unregistered_vendor_requires_registration_before_approval() {
    let s = setup();
    let client = EscrowClient::new(&s.env, &s.contract_id);
    let token = TokenClient::new(&s.env, &s.token);
    let vendor_id = vendor(&s.env, "new vendor");
    let wallet = Address::generate(&s.env);
    let invoice_hash = hash(&s.env, 7);

    client.submit(&invoice_hash, &vendor_id, &200_000, &true);
    assert_eq!(client.status(&invoice_hash), InvoiceStatus::Held);
    assert_eq!(
        client.try_approve(&invoice_hash),
        Err(Ok(Error::VendorNotRegistered))
    );
    assert_eq!(client.status(&invoice_hash), InvoiceStatus::Held);

    client.set_vendor_wallet(&vendor_id, &wallet);
    client.approve(&invoice_hash);
    assert_eq!(client.status(&invoice_hash), InvoiceStatus::Paid);
    assert_eq!(token.balance(&wallet), 200_000);
}

#[test]
fn approval_uses_current_registered_wallet() {
    let s = setup();
    let client = EscrowClient::new(&s.env, &s.contract_id);
    let token = TokenClient::new(&s.env, &s.token);
    let vendor_id = vendor(&s.env, "acme");
    let first_wallet = Address::generate(&s.env);
    let second_wallet = Address::generate(&s.env);

    client.set_vendor_wallet(&vendor_id, &first_wallet);
    client.set_vendor_wallet(&vendor_id, &second_wallet);

    let invoice_hash = hash(&s.env, 8);
    client.submit(&invoice_hash, &vendor_id, &300_000, &false);
    assert_eq!(token.balance(&second_wallet), 300_000);
    assert_eq!(token.balance(&first_wallet), 0);

    let held_hash = hash(&s.env, 11);
    client.submit(&held_hash, &vendor_id, &300_000, &true);
    let third_wallet = Address::generate(&s.env);
    client.set_vendor_wallet(&vendor_id, &third_wallet);
    client.approve(&held_hash);
    assert_eq!(token.balance(&third_wallet), 300_000);
    assert_eq!(token.balance(&second_wallet), 300_000);
}

#[test]
fn roles_are_enforced_for_every_privileged_call() {
    let s = setup();
    let client = EscrowClient::new(&s.env, &s.contract_id);
    let vendor_id = vendor(&s.env, "acme");
    let wallet = Address::generate(&s.env);
    let invoice_hash = hash(&s.env, 12);

    client.set_vendor_wallet(&vendor_id, &wallet);
    client.submit(&invoice_hash, &vendor_id, &100_000, &true);

    s.env.set_auths(&[]);

    let operator_auth = MockAuth {
        address: &s.operator,
        invoke: &MockAuthInvoke {
            contract: &s.contract_id,
            fn_name: "set_vendor_wallet",
            args: (vendor_id.clone(), wallet.clone()).into_val(&s.env),
            sub_invokes: &[],
        },
    };
    s.env.mock_auths(&[operator_auth]);
    assert!(client.try_set_vendor_wallet(&vendor_id, &wallet).is_err());

    let approver_submit_auth = MockAuth {
        address: &s.approver,
        invoke: &MockAuthInvoke {
            contract: &s.contract_id,
            fn_name: "submit",
            args: (invoice_hash.clone(), vendor_id.clone(), 100_000i128, true).into_val(&s.env),
            sub_invokes: &[],
        },
    };
    s.env.mock_auths(&[approver_submit_auth]);
    assert!(client
        .try_submit(&invoice_hash, &vendor_id, &100_000, &true)
        .is_err());

    let operator_reject_auth = MockAuth {
        address: &s.operator,
        invoke: &MockAuthInvoke {
            contract: &s.contract_id,
            fn_name: "reject",
            args: (invoice_hash.clone(),).into_val(&s.env),
            sub_invokes: &[],
        },
    };
    s.env.mock_auths(&[operator_reject_auth]);
    assert!(client.try_reject(&invoice_hash).is_err());

    let operator_submit_auth = MockAuth {
        address: &s.operator,
        invoke: &MockAuthInvoke {
            contract: &s.contract_id,
            fn_name: "submit",
            args: (invoice_hash.clone(), vendor_id.clone(), 100_000i128, true).into_val(&s.env),
            sub_invokes: &[],
        },
    };
    s.env.mock_auths(&[operator_submit_auth]);
    assert_eq!(
        client.try_submit(&invoice_hash, &vendor_id, &100_000, &true),
        Err(Ok(Error::DuplicateInvoice))
    );

    let approver_reject_auth = MockAuth {
        address: &s.approver,
        invoke: &MockAuthInvoke {
            contract: &s.contract_id,
            fn_name: "reject",
            args: (invoice_hash.clone(),).into_val(&s.env),
            sub_invokes: &[],
        },
    };
    s.env.mock_auths(&[approver_reject_auth]);
    client.reject(&invoice_hash);
    assert_eq!(client.status(&invoice_hash), InvoiceStatus::Rejected);
}

#[test]
fn rejected_fake_wallet_hash_does_not_block_genuine_invoice() {
    let s = setup();
    let client = EscrowClient::new(&s.env, &s.contract_id);
    let token = TokenClient::new(&s.env, &s.token);
    let vendor_id = vendor(&s.env, "acme");
    let wallet = Address::generate(&s.env);
    client.set_vendor_wallet(&vendor_id, &wallet);

    let fake_hash = hash(&s.env, 10);
    let genuine_hash = hash(&s.env, 11);

    client.submit(&fake_hash, &vendor_id, &500_000, &true);
    client.reject(&fake_hash);
    assert_eq!(client.status(&fake_hash), InvoiceStatus::Rejected);
    assert_eq!(token.balance(&wallet), 0);

    client.submit(&genuine_hash, &vendor_id, &500_000, &false);
    assert_eq!(client.status(&fake_hash), InvoiceStatus::Rejected);
    assert_eq!(client.status(&genuine_hash), InvoiceStatus::Paid);
    assert_eq!(token.balance(&wallet), 500_000);
    assert_eq!(token.balance(&s.contract_id), CONTRACT_BALANCE - 500_000);
}
