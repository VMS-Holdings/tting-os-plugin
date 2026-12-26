//! Connections to other services. Each file knows one service and turns its answers into the types here;
//! none of them touches the database or the app.
pub mod channeltalk;
pub mod domeggook;
pub mod freshdesk;
pub mod mail;
pub mod page;
pub mod shopify;

/// A product as a supplier shows it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    /// The supplier's number for it.
    pub no: String,
    pub name: String,
    pub url: String,
    /// The shop name on the page, when it says one.
    pub seller: String,
    /// One piece, without delivery.
    pub price: f64,
    /// ISO 4217; empty when the page does not say.
    pub currency: String,
    /// Delivery inside the supplier's country for one order; `None` when unknown.
    pub local_fee: Option<f64>,
    pub stock: Option<i64>,
    pub moq: i64,
    pub options: Vec<FoundOption>,
    pub images: Vec<String>,
    /// `Some(true)`: the supplier allows using the images. `None`: it does not say.
    pub image_ok: Option<bool>,
    pub sold_out: bool,
    /// Taken off sale for good.
    pub ended: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FoundOption {
    /// The supplier's key for the option, stable between reads.
    pub key: String,
    pub name: String,
    /// Added to `Found::price`.
    pub extra: f64,
    pub stock: Option<i64>,
}

/// One order as a shop sends it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Order {
    pub ext_id: String,
    /// The number the buyer sees.
    pub no: String,
    /// RFC 3339 UTC.
    pub at: String,
    pub currency: String,
    pub canceled: bool,
    /// The shop is still waiting for the money.
    pub unpaid: bool,
    pub buyer: Person,
    pub to: Person,
    pub zip: String,
    pub address: String,
    /// The buyer's note for the courier.
    pub memo: String,
    pub lines: Vec<OrderLine>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Person {
    /// The shop's key for the person, when it has one.
    pub ext_id: String,
    pub name: String,
    pub tel: String,
    pub email: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct OrderLine {
    pub ext_id: String,
    /// The shop's own product and option keys, when it has them.
    pub product_ext: String,
    pub variant_ext: String,
    /// The SKU we wrote on the listing.
    pub sku: String,
    pub name: String,
    pub option: String,
    pub qty: i64,
    /// What the buyer paid for the line after discounts, without delivery.
    pub amount: f64,
    /// Cancelled or refunded in the shop.
    pub canceled: bool,
    /// Already sent in the shop: courier and number.
    pub sent: Option<(String, String)>,
}

/// One conversation of a help desk, a mailbox or a file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ask {
    /// The service's key: new messages of the same conversation come with the same key.
    pub ext_id: String,
    pub who: Person,
    pub subject: String,
    pub url: String,
    pub messages: Vec<Said>,
    pub closed: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Said {
    pub ext_id: String,
    /// RFC 3339 UTC.
    pub at: String,
    /// Written by the shop.
    pub me: bool,
    pub text: String,
    /// A photo or a file came with it.
    pub file: bool,
}

/// One read of an inlet. `cursor` is kept and given back on the next read.
#[derive(Debug, Clone, Default)]
pub struct Page {
    pub asks: Vec<Ask>,
    pub cursor: serde_json::Value,
    /// More can be read now.
    pub more: bool,
}
