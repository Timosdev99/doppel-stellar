#![no_std]

use soroban_sdk::{
    contract, contracterror, contractevent, contractimpl, contracttype, token, Address, BytesN,
    Env, String,
};

const TTL_THRESHOLD: u32 = 17_280;
const TTL_EXTEND_TO: u32 = 518_400;

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum Error {
    InvalidConfig = 1,
    VendorNotRegistered = 2,
    DuplicateInvoice = 3,
    InvalidAmount = 4,
    InvoiceNotFound = 5,
    NotHeld = 6,
    InvalidVendorId = 7,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InvoiceStatus {
    Missing,
    Held,
    Paid,
    Rejected,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InvoiceRecord {
    pub vendor_id: String,
    pub amount: i128,
    pub status: InvoiceStatus,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Config {
    pub operator: Address,
    pub approver: Address,
    pub token: Address,
    pub max_auto_amount: i128,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DataKey {
    Config,
    Vendor(String),
    Invoice(BytesN<32>),
}

#[contractevent(topics = ["vend_set"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VendorWalletSet {
    #[topic]
    pub vendor_id: String,
    pub wallet: Address,
}

#[contractevent(topics = ["inv_paid"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InvoicePaid {
    #[topic]
    pub invoice_hash: BytesN<32>,
    pub vendor_id: String,
    pub amount: i128,
}

#[contractevent(topics = ["inv_held"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InvoiceHeld {
    #[topic]
    pub invoice_hash: BytesN<32>,
    pub vendor_id: String,
    pub amount: i128,
}

#[contractevent(topics = ["inv_rej"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InvoiceRejected {
    #[topic]
    pub invoice_hash: BytesN<32>,
    pub vendor_id: String,
    pub amount: i128,
}

#[contract]
pub struct Escrow;

#[contractimpl]
impl Escrow {
    pub fn __constructor(
        env: Env,
        operator: Address,
        approver: Address,
        token: Address,
        max_auto_amount: i128,
    ) -> Result<(), Error> {
        if operator == approver || max_auto_amount <= 0 {
            return Err(Error::InvalidConfig);
        }
        let config = Config {
            operator,
            approver,
            token,
            max_auto_amount,
        };
        env.storage().instance().set(&DataKey::Config, &config);
        touch_instance(&env);
        Ok(())
    }

    pub fn set_vendor_wallet(env: Env, vendor_id: String, wallet: Address) -> Result<(), Error> {
        let config = load_config(&env);
        config.approver.require_auth();
        if vendor_id.is_empty() {
            return Err(Error::InvalidVendorId);
        }
        let key = DataKey::Vendor(vendor_id.clone());
        env.storage().persistent().set(&key, &wallet);
        extend_entry(&env, &key);
        touch_instance(&env);
        VendorWalletSet { vendor_id, wallet }.publish(&env);
        Ok(())
    }

    pub fn submit(
        env: Env,
        invoice_hash: BytesN<32>,
        vendor_id: String,
        amount: i128,
        hold: bool,
    ) -> Result<(), Error> {
        let config = load_config(&env);
        config.operator.require_auth();
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }
        if vendor_id.is_empty() {
            return Err(Error::InvalidVendorId);
        }

        let invoice_key = DataKey::Invoice(invoice_hash.clone());
        if env.storage().persistent().has(&invoice_key) {
            return Err(Error::DuplicateInvoice);
        }

        let vendor_key = DataKey::Vendor(vendor_id.clone());
        let registered_wallet: Option<Address> = env.storage().persistent().get(&vendor_key);

        if hold || amount > config.max_auto_amount {
            let record = InvoiceRecord {
                vendor_id: vendor_id.clone(),
                amount,
                status: InvoiceStatus::Held,
            };
            env.storage().persistent().set(&invoice_key, &record);
            extend_entry(&env, &invoice_key);
            touch_instance(&env);
            InvoiceHeld {
                invoice_hash,
                vendor_id,
                amount,
            }
            .publish(&env);
            return Ok(());
        }

        let wallet = registered_wallet.ok_or(Error::VendorNotRegistered)?;
        let record = InvoiceRecord {
            vendor_id: vendor_id.clone(),
            amount,
            status: InvoiceStatus::Paid,
        };
        env.storage().persistent().set(&invoice_key, &record);
        extend_entry(&env, &invoice_key);
        extend_entry(&env, &vendor_key);
        touch_instance(&env);
        transfer(&env, &config.token, &wallet, amount);
        InvoicePaid {
            invoice_hash,
            vendor_id,
            amount,
        }
        .publish(&env);
        Ok(())
    }

    pub fn approve(env: Env, invoice_hash: BytesN<32>) -> Result<(), Error> {
        let config = load_config(&env);
        config.approver.require_auth();

        let invoice_key = DataKey::Invoice(invoice_hash.clone());
        let mut record: InvoiceRecord = env
            .storage()
            .persistent()
            .get(&invoice_key)
            .ok_or(Error::InvoiceNotFound)?;
        if record.status != InvoiceStatus::Held {
            return Err(Error::NotHeld);
        }

        let vendor_key = DataKey::Vendor(record.vendor_id.clone());
        let wallet: Address = env
            .storage()
            .persistent()
            .get(&vendor_key)
            .ok_or(Error::VendorNotRegistered)?;

        record.status = InvoiceStatus::Paid;
        env.storage().persistent().set(&invoice_key, &record);
        extend_entry(&env, &invoice_key);
        extend_entry(&env, &vendor_key);
        touch_instance(&env);
        transfer(&env, &config.token, &wallet, record.amount);
        InvoicePaid {
            invoice_hash,
            vendor_id: record.vendor_id,
            amount: record.amount,
        }
        .publish(&env);
        Ok(())
    }

    pub fn reject(env: Env, invoice_hash: BytesN<32>) -> Result<(), Error> {
        let config = load_config(&env);
        config.approver.require_auth();

        let invoice_key = DataKey::Invoice(invoice_hash.clone());
        let mut record: InvoiceRecord = env
            .storage()
            .persistent()
            .get(&invoice_key)
            .ok_or(Error::InvoiceNotFound)?;
        if record.status != InvoiceStatus::Held {
            return Err(Error::NotHeld);
        }

        record.status = InvoiceStatus::Rejected;
        env.storage().persistent().set(&invoice_key, &record);
        extend_entry(&env, &invoice_key);
        touch_instance(&env);
        InvoiceRejected {
            invoice_hash,
            vendor_id: record.vendor_id,
            amount: record.amount,
        }
        .publish(&env);
        Ok(())
    }

    pub fn status(env: Env, invoice_hash: BytesN<32>) -> InvoiceStatus {
        let key = DataKey::Invoice(invoice_hash);
        env.storage()
            .persistent()
            .get::<_, InvoiceRecord>(&key)
            .map(|record| record.status)
            .unwrap_or(InvoiceStatus::Missing)
    }
}

fn load_config(env: &Env) -> Config {
    env.storage()
        .instance()
        .get(&DataKey::Config)
        .expect("contract is not initialized")
}

fn touch_instance(env: &Env) {
    env.storage()
        .instance()
        .extend_ttl(TTL_THRESHOLD, TTL_EXTEND_TO);
}

fn extend_entry(env: &Env, key: &DataKey) {
    env.storage()
        .persistent()
        .extend_ttl(key, TTL_THRESHOLD, TTL_EXTEND_TO);
}

fn transfer(env: &Env, token_address: &Address, to: &Address, amount: i128) {
    token::Client::new(env, token_address).transfer(&env.current_contract_address(), to, &amount);
}

mod test;
